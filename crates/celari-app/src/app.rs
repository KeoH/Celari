//! Root `CelariApp` desktop editor state, `eframe::App` loop, `egui_dock` workspace,
//! audio-driven master clock playback sync, atomic `.clr` save/open, and asset import.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use celari_audio::{
    AudioEngine, AudioSource, TimelineAudioClip, WaveformPeaks, build_audio_source,
    collect_timeline_audio_clips, decode_bytes,
};
use celari_model::elements::{
    AudioClipPlacement, AudioSyncMode, BitmapInstance, ColorEffect, DisplayElement, FillStyle,
    PathElement, SymbolInstance, SymbolPlayback, Transform2D,
};
use celari_model::eval_types::OnionSkinConfig;
use celari_model::ids::{AudioAssetId, BitmapAssetId, ElementId, ExternalLibraryId, SymbolId};
use celari_model::project::{
    AudioAssetMeta, BitmapAssetMeta, BlendMode, ColorRgba8, ExternalLibraryRef, Project,
    ProjectMetadata, StageSettings,
};
use celari_model::timeline::{Keyframe, KeyframeContent, Layer, LayerKind};
use celari_model::{
    AddElementCommand, AddLayerCommand, AddSceneCommand, AssetStore,
    BreakApartSymbolInstanceCommand, Command, CommandHistory, DeleteSceneCommand,
    DuplicateElementsCommand, DuplicateSceneCommand, GroupElementsCommand,
    ImportExternalPaletteCommand, ImportExternalSymbolCommand, InsertBlankKeyframeCommand,
    InsertFrameCommand, InsertKeyframeCommand, RemoveElementCommand, RemoveFrameCommand,
    RenameSceneCommand, ReorderSceneCommand, ReplaceKeyframeElementsCommand,
    SyncExternalLibraryCommand, UngroupElementsCommand, UnlinkSymbolCommand,
    UpdateDocumentSettingsCommand, UpdateShapeStyleCommand, load_project,
    make_relative_library_path, resolve_library_path, save_library_master, save_project,
};
use celari_render::image_data_from_dynamic_image;
use celari_vector::{can_close_open_subpath, join_open_vector_groups, open_subpath_endpoints};
use egui::{
    Color32, CornerRadius, CursorIcon, Rect, ResizeDirection, RichText, Sense, Stroke, Ui,
    ViewportCommand, pos2, vec2,
};
use egui_dock::{DockArea, DockState, NodeIndex, TabViewer};
use peniko::ImageData;

use crate::align::{FlipAxis, apply_flip_selection};
use crate::clipboard::ElementClipboard;
use crate::document_dialog::DocumentSettingsDialog;
use crate::export_dialog::ExportDialog;
use crate::path_actions::{
    apply_boolean_combine, apply_convert_lines_to_fills, apply_offset_fill_selection,
    apply_optimize_selection, apply_smooth_selection, apply_straighten_selection,
};
use celari_vector::BooleanOp;
use crate::i18n::{AppPreferences, Language, load_preferences, save_preferences};
use crate::icons::{
    paint_celari_brand_mark, paint_panel_bottom_icon, paint_panel_left_icon,
    paint_panel_right_icon, paint_redo_icon, paint_settings_icon, paint_tool_vector_icon,
    paint_undo_icon, paint_window_close_icon, paint_window_maximize_icon,
    paint_window_minimize_icon, paint_window_restore_icon,
};
use crate::inspector::{
    InspectorPanel, LibraryDragItem, LibraryViewSource, LoadedExternalLibrary,
};
use crate::recent_projects::RecentProjectsStore;
use crate::scene_panel::{ScenePanel, ScenePanelAction};
use crate::shortcuts::{
    ShortcutAction, ShortcutCategory, ToolKind, collect_frame_shortcuts, filter_shortcuts,
};
use crate::stage::{StageContextAction, StageViewport, SymbolParentContext};
use crate::tablet::PressureCurve;
use crate::theme::{ThemeMode, ThemeTokens};
use crate::timeline_ui::TimelinePanel;
use crate::tools::ToolController;
use crate::welcome::{
    WelcomeError, WelcomeScreenState, build_demo_project, scan_recovery_snapshot,
    show_welcome_screen,
};

/// Shared snapshot updated for crash-recovery saving inside the panic hook.
pub type RecoverySlot = Arc<Mutex<Option<(Project, AssetStore)>>>;

/// Dockable workspace tabs managed by `egui_dock 0.22`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DockTab {
    Stage,
    Timeline,
}

/// Default world-space endpoint snapping tolerance used when joining open paths.
pub const DEFAULT_JOIN_TOLERANCE_WORLD: f64 = 20.0;

/// Returns `true` if `selected_ids` contains 2+ open single-subpath shapes or a single open
/// shape whose endpoints are close enough to self-close.
pub fn can_join_selection(
    elements: &[DisplayElement],
    selected_ids: &[ElementId],
    tolerance: f64,
) -> bool {
    let mut open_count = 0usize;
    let mut has_self_closable = false;
    for el in elements {
        if !selected_ids.contains(&el.id()) {
            continue;
        }
        let DisplayElement::VectorObject(g) = el else {
            continue;
        };
        let affine = g.transform.to_affine();
        for shape in &g.shapes {
            if let Some(ep) = open_subpath_endpoints(&shape.path, affine) {
                open_count += 1;
                if can_close_open_subpath(&shape.path) && ep.start.distance(ep.end) <= tolerance {
                    has_self_closable = true;
                }
            }
        }
    }
    open_count >= 2 || has_self_closable
}

/// Joins open single-subpath vector shapes among `selected_ids` on `layer_idx` as an undoable
/// command. Updates `selected_ids` to the resulting merged groups on success and returns
/// `(welds_performed, closed_count)`.
#[allow(clippy::too_many_arguments)]
pub fn apply_join_selected_paths(
    project: &mut Project,
    history: &mut CommandHistory,
    scene_idx: usize,
    layer_idx: usize,
    current_frame: u32,
    selected_ids: &mut Vec<ElementId>,
    fill_on_close: Option<FillStyle>,
    tolerance: f64,
) -> Option<(usize, usize)> {
    if selected_ids.is_empty() {
        return None;
    }
    let scene = project.scenes.get(scene_idx)?;
    let layer = scene.timeline.layers.get(layer_idx)?;
    if layer.locked {
        return None;
    }
    let elements = layer
        .keyframe_at(current_frame)
        .and_then(|(_, kf)| kf.content.as_vector())?;

    let mut selected_groups = Vec::new();
    let mut first_insert_pos: Option<usize> = None;
    let mut non_vector_selected = Vec::new();
    for (idx, el) in elements.iter().enumerate() {
        if !selected_ids.contains(&el.id()) {
            continue;
        }
        match el {
            DisplayElement::VectorObject(g) => {
                if first_insert_pos.is_none() {
                    first_insert_pos = Some(idx);
                }
                selected_groups.push(g.clone());
            }
            _ => non_vector_selected.push(el.id()),
        }
    }
    let insert_pos = first_insert_pos?;
    let report = join_open_vector_groups(&selected_groups, tolerance, true, fill_on_close)?;

    let mut new_elements = Vec::with_capacity(elements.len());
    let mut inserted = false;
    for (idx, el) in elements.iter().enumerate() {
        if !inserted && idx == insert_pos {
            new_elements.extend(
                report
                    .groups
                    .iter()
                    .cloned()
                    .map(DisplayElement::VectorObject),
            );
            inserted = true;
        }
        if selected_ids.contains(&el.id()) && matches!(el, DisplayElement::VectorObject(_)) {
            continue;
        }
        new_elements.push(el.clone());
    }
    if !inserted {
        new_elements.extend(
            report
                .groups
                .iter()
                .cloned()
                .map(DisplayElement::VectorObject),
        );
    }

    let cmd = ReplaceKeyframeElementsCommand::new(scene.id, layer.id, current_frame, new_elements);
    history.execute(Box::new(cmd), project).ok()?;

    let mut next_selected = report.merged_group_ids;
    next_selected.extend(non_vector_selected);
    if !next_selected.is_empty() {
        *selected_ids = next_selected;
    }
    Some((report.welds_performed, report.closed_count))
}

/// Direction for intra-layer Z-order arrangement of selected elements.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArrangeDirection {
    BringToFront,
    BringForward,
    SendBackward,
    SendToBack,
}

/// Returns `(can_move_forward, can_move_backward)` for `selected_ids` within `elements`.
pub fn selection_arrange_bounds(
    elements: &[DisplayElement],
    selected_ids: &[ElementId],
) -> (bool, bool) {
    if selected_ids.is_empty() || elements.len() < 2 {
        return (false, false);
    }
    let can_move_forward = elements
        .windows(2)
        .any(|w| selected_ids.contains(&w[0].id()) && !selected_ids.contains(&w[1].id()));
    let can_move_backward = elements
        .windows(2)
        .any(|w| !selected_ids.contains(&w[0].id()) && selected_ids.contains(&w[1].id()));
    (can_move_forward, can_move_backward)
}

/// Computes the reordered element vector for `dir`, returning `None` if no change occurs.
pub fn compute_arranged_elements(
    elements: &[DisplayElement],
    selected_ids: &[ElementId],
    dir: ArrangeDirection,
) -> Option<Vec<DisplayElement>> {
    if selected_ids.is_empty() || elements.len() < 2 {
        return None;
    }
    let reordered = match dir {
        ArrangeDirection::BringToFront => {
            let (selected, mut rest): (Vec<_>, Vec<_>) = elements
                .iter()
                .cloned()
                .partition(|e| selected_ids.contains(&e.id()));
            rest.extend(selected);
            rest
        }
        ArrangeDirection::SendToBack => {
            let (mut selected, rest): (Vec<_>, Vec<_>) = elements
                .iter()
                .cloned()
                .partition(|e| selected_ids.contains(&e.id()));
            selected.extend(rest);
            selected
        }
        ArrangeDirection::BringForward => {
            let mut v = elements.to_vec();
            for i in (0..v.len() - 1).rev() {
                if selected_ids.contains(&v[i].id()) && !selected_ids.contains(&v[i + 1].id()) {
                    v.swap(i, i + 1);
                }
            }
            v
        }
        ArrangeDirection::SendBackward => {
            let mut v = elements.to_vec();
            for i in 1..v.len() {
                if selected_ids.contains(&v[i].id()) && !selected_ids.contains(&v[i - 1].id()) {
                    v.swap(i - 1, i);
                }
            }
            v
        }
    };
    if elements
        .iter()
        .map(DisplayElement::id)
        .eq(reordered.iter().map(DisplayElement::id))
    {
        return None;
    }
    Some(reordered)
}

/// Reorders `selected_ids` within the active keyframe on `layer_idx` as an undoable command.
/// Returns `true` if the layer order changed.
pub fn apply_arrange_selection(
    project: &mut Project,
    history: &mut CommandHistory,
    scene_idx: usize,
    layer_idx: usize,
    current_frame: u32,
    selected_ids: &[ElementId],
    dir: ArrangeDirection,
) -> bool {
    let Some(scene) = project.scenes.get(scene_idx) else {
        return false;
    };
    let Some(layer) = scene.timeline.layers.get(layer_idx) else {
        return false;
    };
    if layer.locked {
        return false;
    }
    let Some(els) = layer
        .keyframe_at(current_frame)
        .and_then(|(_, kf)| kf.content.as_vector())
    else {
        return false;
    };
    let Some(reordered) = compute_arranged_elements(els, selected_ids, dir) else {
        return false;
    };
    let cmd =
        ReplaceKeyframeElementsCommand::new(scene.id, layer.id, current_frame, reordered);
    history.execute(Box::new(cmd), project).is_ok()
}

/// How an imported raster image is fitted onto the scene stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageFitMode {
    Contain,
    Cover,
    Stretch,
    OriginalCentered,
}

/// Functional role for placing a raster image into a scene.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImagePlacementRole {
    Background,
    Guide,
}

/// Supported raster image extensions for import and drag-and-drop.
pub(crate) const SUPPORTED_IMAGE_EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "webp", "bmp", "gif", "tif", "tiff", "ppm", "pnm",
];

/// Computes a `Transform2D` positioning and scaling a bitmap of `(img_w, img_h)` relative
/// to a stage of `(stage_w, stage_h)` according to `mode`.
pub fn compute_image_stage_transform(
    img_w: u32,
    img_h: u32,
    stage_w: u32,
    stage_h: u32,
    mode: ImageFitMode,
) -> Transform2D {
    let iw = f64::from(img_w.max(1));
    let ih = f64::from(img_h.max(1));
    let sw = f64::from(stage_w.max(1));
    let sh = f64::from(stage_h.max(1));

    match mode {
        ImageFitMode::Contain => {
            let s = (sw / iw).min(sh / ih);
            Transform2D {
                x: (sw - iw * s) * 0.5,
                y: (sh - ih * s) * 0.5,
                scale_x: s,
                scale_y: s,
                ..Transform2D::IDENTITY
            }
        }
        ImageFitMode::Cover => {
            let s = (sw / iw).max(sh / ih);
            Transform2D {
                x: (sw - iw * s) * 0.5,
                y: (sh - ih * s) * 0.5,
                scale_x: s,
                scale_y: s,
                ..Transform2D::IDENTITY
            }
        }
        ImageFitMode::Stretch => Transform2D {
            x: 0.0,
            y: 0.0,
            scale_x: sw / iw,
            scale_y: sh / ih,
            ..Transform2D::IDENTITY
        },
        ImageFitMode::OriginalCentered => Transform2D {
            x: (sw - iw) * 0.5,
            y: (sh - ih) * 0.5,
            scale_x: 1.0,
            scale_y: 1.0,
            ..Transform2D::IDENTITY
        },
    }
}

/// Navigation action deferred behind the unsaved-changes confirmation dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PendingProjectTransition {
    GoWelcome,
    OpenNewProjectDialog,
    OpenProjectDialog,
    OpenRecentPath(PathBuf),
    OpenDemoProject,
    QuitApp,
}

/// Tracks a single level of in-place symbol editing (double-clicking a SymbolInstance).
#[derive(Debug)]
pub struct SymbolEditEntry {
    pub symbol_id: SymbolId,
    pub symbol_name: String,
    pub original_timeline: celari_model::Timeline,
    pub parent_history: CommandHistory,
    pub scratch_scene_id: celari_model::SceneId,
    pub return_scene_idx: usize,
    pub return_layer_idx: usize,
    pub return_frame: u32,
    pub instance_transform: celari_model::Transform2D,
}

/// Active category tab inside the 2-column Preferences dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsTab {
    #[default]
    General,
    Drawing,
    Stage,
    Animation,
    Performance,
    Shortcuts,
}

/// Complete Alpha 1 Celari desktop application state.
pub struct CelariApp {
    pub has_active_project: bool,
    pub project: Project,
    pub assets: AssetStore,
    pub history: CommandHistory,
    pub project_path: Option<PathBuf>,
    pub scene_idx: usize,
    pub current_frame: u32,
    pub is_playing: bool,
    pub onion_skin: OnionSkinConfig,
    pub theme_mode: ThemeMode,
    pub language: Language,
    pub prefs: AppPreferences,
    pub settings_tab: SettingsTab,
    pub shortcuts_search: String,
    ffmpeg_check_status: Option<Result<String, String>>,
    applied_ui_scale: f32,
    last_autosave: Instant,
    pub focus_mode: bool,
    pub show_toolbar: bool,
    pub show_timeline: bool,
    pub show_properties: bool,
    pub show_library: bool,
    pub settings_open: bool,
    pub tools: ToolController,
    pub clipboard: ElementClipboard,
    pub stage: StageViewport,
    pub timeline_panel: TimelinePanel,
    pub inspector_panel: InspectorPanel,
    pub scene_panel: ScenePanel,
    pub document_dialog: DocumentSettingsDialog,
    pub export_dialog: ExportDialog,
    pub external_libraries: Vec<LoadedExternalLibrary>,
    pub audio_engine: AudioEngine,
    pub audio_sources: HashMap<AudioAssetId, Arc<dyn AudioSource>>,
    pub waveforms: HashMap<AudioAssetId, WaveformPeaks>,
    pub bitmaps: HashMap<BitmapAssetId, ImageData>,
    pub dock_state: DockState<DockTab>,
    pub status_message: Option<String>,
    pub active_library_drag: Option<LibraryDragItem>,
    pub pending_dropped_bitmap: Option<(BitmapAssetId, String)>,
    pub recent_projects: RecentProjectsStore,
    pub welcome_state: WelcomeScreenState,
    pub pending_transition: Option<PendingProjectTransition>,
    pub allow_close: bool,
    pub symbol_edit_stack: Vec<SymbolEditEntry>,
    recovery_slot: Option<RecoverySlot>,
    playback_wall_start: Option<(Instant, u32)>,
    theme_applied: Option<ThemeMode>,
    persist_preferences: bool,
}

impl CelariApp {
    /// Initializes `CelariApp` inside `eframe`, starting on the Welcome / Recent Projects screen.
    pub fn new(cc: &eframe::CreationContext<'_>, recovery_slot: Option<RecoverySlot>) -> Self {
        let prefs = load_preferences();
        let project = Project::new_default();
        let wgpu_state = if prefs.prefer_gpu {
            cc.wgpu_render_state.as_ref()
        } else {
            None
        };
        let stage = StageViewport::new(wgpu_state, project.settings.width, project.settings.height);
        let audio_engine = AudioEngine::start_or_headless(&project.settings);

        let mut app = Self::from_parts(project, AssetStore::new(), stage, audio_engine, recovery_slot);
        app.persist_preferences = true;
        app.apply_preferences(prefs);
        app.has_active_project = false;
        app.recent_projects = RecentProjectsStore::load_default();
        let recovery_dir = std::env::temp_dir().join("celari_recovery");
        app.welcome_state.pending_recovery = scan_recovery_snapshot(&recovery_dir);
        app.sync_recovery_snapshot();
        app.theme_mode.tokens().apply(&cc.egui_ctx);
        app.theme_applied = Some(app.theme_mode);
        let zoom = app.prefs.ui_scale.clamp(0.9, 1.3);
        cc.egui_ctx.set_zoom_factor(zoom);
        app.applied_ui_scale = zoom;
        app
    }

    /// Creates a completely headless `CelariApp` with an active default project
    /// (used for `--smoke-test`, screenshot capture, and editor unit/integration tests).
    pub fn new_headless() -> Self {
        let project = Project::new_default();
        let stage = StageViewport::new(None, project.settings.width, project.settings.height);
        let audio_engine = AudioEngine::headless(&project.settings);
        Self::from_parts(project, AssetStore::new(), stage, audio_engine, None)
    }

    /// Creates a headless `CelariApp` starting on the Welcome screen (for UI/flow tests).
    pub fn new_headless_welcome() -> Self {
        let mut app = Self::new_headless();
        app.has_active_project = false;
        app.sync_recovery_snapshot();
        app
    }

    /// Updates the active UI language and persists preferences when running in desktop GUI mode.
    pub fn set_language(&mut self, language: Language) {
        if self.language != language || self.prefs.language != language {
            self.language = language;
            self.prefs.language = language;
            self.save_current_preferences();
        }
    }

    /// Updates the active theme mode and persists preferences when running in desktop GUI mode.
    pub fn set_theme_mode(&mut self, mode: ThemeMode) {
        if self.theme_mode != mode || self.prefs.theme_mode != mode {
            self.theme_mode = mode;
            self.prefs.theme_mode = mode;
            self.save_current_preferences();
        }
    }

    /// Applies all fields of `prefs` onto the live application state.
    pub fn apply_preferences(&mut self, mut prefs: AppPreferences) {
        prefs.ui_scale = prefs.ui_scale.clamp(0.9, 1.3);
        prefs.inspector_width = prefs.inspector_width.clamp(276.0, 360.0);
        prefs.undo_limit = prefs.undo_limit.clamp(50, 1000);
        prefs.tablet_min_pressure = prefs.tablet_min_pressure.clamp(0.0, 0.95);
        prefs.tablet_max_pressure = prefs
            .tablet_max_pressure
            .clamp(prefs.tablet_min_pressure + 0.05, 1.0);
        prefs.default_pencil_smoothing = prefs.default_pencil_smoothing.clamp(0.0, 0.95);
        prefs.default_brush_smoothing = prefs.default_brush_smoothing.clamp(0.0, 0.95);
        prefs.default_grid_size = prefs.default_grid_size.clamp(4.0, 256.0);
        prefs.snap_tolerance_px = prefs.snap_tolerance_px.clamp(2.0, 24.0);
        prefs.onion_base_opacity = prefs.onion_base_opacity.clamp(0.05, 1.0);

        self.language = prefs.language;
        self.theme_mode = prefs.theme_mode;
        if prefs.remember_panels {
            self.show_toolbar = prefs.show_toolbar;
            self.show_timeline = prefs.show_timeline;
            self.show_properties = prefs.show_properties;
            self.show_library = prefs.show_library;
        }
        self.history.set_max_undo(Some(prefs.undo_limit));

        // Drawing & Tablet defaults
        self.tools.settings.object_drawing = prefs.default_object_drawing;
        self.tools.settings.tablet_settings.pressure_curve = prefs.tablet_curve;
        self.tools.settings.tablet_settings.min_pressure = prefs.tablet_min_pressure;
        self.tools.settings.tablet_settings.max_pressure = prefs.tablet_max_pressure;
        self.tools.settings.tablet_settings.use_tilt = prefs.tablet_use_tilt;
        self.tools.settings.tablet_settings.auto_eraser_tip = prefs.tablet_auto_eraser_tip;
        self.tools.settings.pencil_config.smoothing = prefs.default_pencil_smoothing;
        self.tools.settings.auto_close_pencil = prefs.default_pencil_auto_close;
        self.tools.settings.pencil_close_distance = prefs.default_pencil_close_dist;
        self.tools.settings.brush_config.smoothing = prefs.default_brush_smoothing;

        // Stage & Snapping defaults
        self.tools.snap.grid_size = prefs.default_grid_size;
        self.tools.snap.show_grid = prefs.show_grid_on_start;
        self.tools.snap.show_rulers = prefs.show_rulers_on_start;
        self.tools.snap.snap_to_grid = prefs.snap_to_grid_on_start;
        self.tools.snap.snap_to_guides = prefs.snap_to_guides_on_start;
        self.tools.snap.snap_to_objects = prefs.snap_to_objects_on_start;
        self.tools.snap.snap_to_stage = prefs.snap_to_stage_on_start;
        self.stage.snap_tolerance_px = prefs.snap_tolerance_px;
        self.stage.invert_zoom_wheel = prefs.invert_zoom_wheel;
        self.stage.clip_to_stage = prefs.clip_to_stage_on_start;

        // Onion Skin defaults
        self.onion_skin.prev_frames = prefs.onion_prev_frames;
        self.onion_skin.next_frames = prefs.onion_next_frames;
        self.onion_skin.base_opacity = prefs.onion_base_opacity;
        self.onion_skin.outlines_only = prefs.onion_outlines_only;
        self.onion_skin.prev_tint = ColorRgba8::new(
            prefs.onion_prev_rgb[0],
            prefs.onion_prev_rgb[1],
            prefs.onion_prev_rgb[2],
            0x42,
        );
        self.onion_skin.next_tint = ColorRgba8::new(
            prefs.onion_next_rgb[0],
            prefs.onion_next_rgb[1],
            prefs.onion_next_rgb[2],
            0x3D,
        );

        // Export defaults
        self.export_dialog.apply_preference_defaults(
            &prefs.default_export_format,
            prefs.default_export_transparent_png,
            prefs.ffmpeg_path.clone(),
            prefs.prefer_gpu,
        );

        self.inspector_panel.sections = prefs.inspector_sections.clone();
        self.prefs = prefs;
    }

    /// Synchronizes live runtime fields from `self.prefs` and persists to disk if enabled.
    pub fn save_current_preferences(&mut self) {
        if self.prefs.remember_panels {
            self.prefs.show_toolbar = self.show_toolbar;
            self.prefs.show_timeline = self.show_timeline;
            self.prefs.show_properties = self.show_properties;
            self.prefs.show_library = self.show_library;
        }
        self.prefs.inspector_sections = self.inspector_panel.sections.clone();
        self.language = self.prefs.language;
        self.theme_mode = self.prefs.theme_mode;
        self.history.set_max_undo(Some(self.prefs.undo_limit));
        self.stage.snap_tolerance_px = self.prefs.snap_tolerance_px.clamp(2.0, 24.0);
        self.stage.invert_zoom_wheel = self.prefs.invert_zoom_wheel;
        if self.persist_preferences {
            save_preferences(&self.prefs);
        }
    }

    fn from_parts(
        project: Project,
        assets: AssetStore,
        stage: StageViewport,
        audio_engine: AudioEngine,
        recovery_slot: Option<RecoverySlot>,
    ) -> Self {
        let mut dock_state = DockState::new(vec![DockTab::Stage]);
        dock_state
            .main_surface_mut()
            .split_below(NodeIndex::root(), 0.72, vec![DockTab::Timeline]);

        let app = Self {
            has_active_project: true,
            project,
            assets,
            history: CommandHistory::new(),
            project_path: None,
            scene_idx: 0,
            current_frame: 0,
            is_playing: false,
            onion_skin: OnionSkinConfig::default(),
            theme_mode: ThemeMode::GrafitoSuave,
            language: Language::default(),
            prefs: AppPreferences::default(),
            settings_tab: SettingsTab::General,
            shortcuts_search: String::new(),
            ffmpeg_check_status: None,
            applied_ui_scale: 1.0,
            last_autosave: Instant::now(),
            focus_mode: false,
            show_toolbar: true,
            show_timeline: true,
            show_properties: true,
            show_library: true,
            settings_open: false,
            tools: ToolController::new(),
            clipboard: ElementClipboard::new(),
            stage,
            timeline_panel: TimelinePanel::new(),
            inspector_panel: InspectorPanel::new(),
            scene_panel: ScenePanel::new(),
            document_dialog: DocumentSettingsDialog::new(),
            export_dialog: ExportDialog::new(),
            external_libraries: Vec::new(),
            audio_engine,
            audio_sources: HashMap::new(),
            waveforms: HashMap::new(),
            bitmaps: HashMap::new(),
            dock_state,
            status_message: None,
            active_library_drag: None,
            pending_dropped_bitmap: None,
            recent_projects: RecentProjectsStore::new_in_memory(),
            welcome_state: WelcomeScreenState::default(),
            pending_transition: None,
            allow_close: false,
            symbol_edit_stack: Vec::new(),
            recovery_slot,
            playback_wall_start: None,
            theme_applied: None,
            persist_preferences: false,
        };
        app.sync_recovery_snapshot();
        app
    }

    /// Toggles Play/Pause and synchronizes the `AudioEngine` master sample clock.
    pub fn toggle_play(&mut self) {
        if self.is_playing {
            self.pause_playback();
        } else {
            self.start_playback();
        }
    }

    pub fn start_playback(&mut self) {
        let total = self.scene_total_frames().max(1);
        if self.current_frame >= total {
            self.current_frame = 0;
        }
        let _ = self.audio_engine.seek_frame(self.current_frame);
        let _ = self.audio_engine.play();
        self.playback_wall_start = Some((Instant::now(), self.current_frame));
        self.is_playing = true;
    }

    pub fn pause_playback(&mut self) {
        self.is_playing = false;
        self.playback_wall_start = None;
        let _ = self.audio_engine.pause();
    }

    /// Steps to `frame`, triggers click-free `celari-audio` scrubbing, and clamps cleanly.
    pub fn seek_and_scrub(&mut self, frame: u32) {
        self.current_frame = frame;
        let _ = self.audio_engine.scrub_frame(frame);
        if self.is_playing {
            self.playback_wall_start = Some((Instant::now(), frame));
        }
    }

    /// Advances `current_frame` during playback from the audio master clock (`sample_to_frame`),
    /// with wall-clock fallback when running without an audio output hardware device.
    pub fn advance_playback_clock(&mut self) {
        if !self.is_playing {
            return;
        }
        let total = self.scene_total_frames().max(1);

        let next_frame = if self.audio_engine.has_audio_device() {
            let sample = self.audio_engine.current_sample();
            self.project
                .settings
                .fps
                .sample_to_frame(sample, self.project.settings.audio_sample_rate)
        } else if let Some((started_at, start_frame)) = self.playback_wall_start {
            let elapsed = started_at.elapsed().as_secs_f64();
            let delta = (elapsed * self.project.settings.fps.as_f64()).floor() as u32;
            let f = start_frame.saturating_add(delta);
            let _ = self.audio_engine.seek_frame(f);
            f
        } else {
            self.current_frame
        };

        if next_frame >= total {
            if self.timeline_panel.loop_playback {
                self.current_frame = 0;
                let _ = self.audio_engine.seek_frame(0);
                self.playback_wall_start = Some((Instant::now(), 0));
            } else {
                self.current_frame = total - 1;
                self.pause_playback();
            }
        } else {
            self.current_frame = next_frame;
        }
    }

    pub fn scene_total_frames(&self) -> u32 {
        self.project
            .scenes
            .get(self.scene_idx)
            .map(|s| s.timeline.total_frames().max(1))
            .unwrap_or(1)
    }

        /// Dispatches a keyboard `ShortcutAction` cleanly (callable both in UI and headless tests).
    pub fn handle_shortcut(&mut self, action: ShortcutAction) {
        match action {
            ShortcutAction::SelectTool(tool) => {
                if self.tools.is_dragging() {
                    self.tools.cancel_drag(
                        &mut self.project,
                        self.scene_idx,
                        self.timeline_panel.active_layer_idx,
                        self.current_frame,
                    );
                }
                if self.tools.has_active_polyline() && tool != ToolKind::Line {
                    if self.tools.active_polyline_vertex_count() >= 2 {
                        let _ = self.tools.finish_polyline(
                            false,
                            &mut self.project,
                            &mut self.history,
                            self.scene_idx,
                            self.timeline_panel.active_layer_idx,
                            self.current_frame,
                        );
                    } else {
                        self.tools.cancel_polyline();
                    }
                }
                if self.tools.has_active_pen() && tool != ToolKind::Pen {
                    if self.tools.active_pen_node_count() >= 2 {
                        let _ = self.tools.finish_pen(
                            false,
                            &mut self.project,
                            &mut self.history,
                            self.scene_idx,
                            self.timeline_panel.active_layer_idx,
                            self.current_frame,
                        );
                    } else {
                        self.tools.cancel_pen();
                    }
                }
                if self.tools.has_active_poly_lasso() && tool != ToolKind::Lasso {
                    self.tools.cancel_poly_lasso();
                }
                self.tools.active_tool = tool;
            }
            ShortcutAction::PlayPause => {
                if self.tools.has_active_polyline() {
                    if self.tools.active_polyline_vertex_count() >= 2 {
                        let _ = self.tools.finish_polyline(
                            false,
                            &mut self.project,
                            &mut self.history,
                            self.scene_idx,
                            self.timeline_panel.active_layer_idx,
                            self.current_frame,
                        );
                        self.sync_recovery_snapshot();
                    } else {
                        self.tools.cancel_polyline();
                    }
                    return;
                }
                if self.tools.has_active_pen() {
                    if self.tools.active_pen_node_count() >= 2 {
                        let _ = self.tools.finish_pen(
                            false,
                            &mut self.project,
                            &mut self.history,
                            self.scene_idx,
                            self.timeline_panel.active_layer_idx,
                            self.current_frame,
                        );
                        self.sync_recovery_snapshot();
                    } else {
                        self.tools.cancel_pen();
                    }
                    return;
                }
                if self.tools.has_active_poly_lasso() {
                    self.tools.finish_poly_lasso(
                        false,
                        &self.project,
                        self.scene_idx,
                        self.timeline_panel.active_layer_idx,
                        self.current_frame,
                    );
                    return;
                }
                self.toggle_play();
            }
            ShortcutAction::PrevFrame => {
                if self.is_playing {
                    self.pause_playback();
                }
                let prev = self.current_frame.saturating_sub(1);
                self.seek_and_scrub(prev);
            }
            ShortcutAction::NextFrame => {
                if self.is_playing {
                    self.pause_playback();
                }
                let next = self.current_frame.saturating_add(1);
                self.seek_and_scrub(next);
            }
            ShortcutAction::InsertFrame => {
                if let Some((sid, lid)) = self.active_scene_layer_ids() {
                    let _ = self.history.execute(
                        Box::new(InsertFrameCommand::new(sid, lid, self.current_frame)),
                        &mut self.project,
                    );
                }
            }
            ShortcutAction::RemoveFrame => {
                if let Some((sid, lid)) = self.active_scene_layer_ids() {
                    let _ = self.history.execute(
                        Box::new(RemoveFrameCommand::new(sid, lid, self.current_frame)),
                        &mut self.project,
                    );
                }
            }
            ShortcutAction::InsertKeyframe => {
                if let Some((sid, lid)) = self.active_scene_layer_ids() {
                    let _ = self.history.execute(
                        Box::new(InsertKeyframeCommand::new(sid, lid, self.current_frame)),
                        &mut self.project,
                    );
                }
            }
            ShortcutAction::InsertBlankKeyframe => {
                if let Some((sid, lid)) = self.active_scene_layer_ids() {
                    let _ = self.history.execute(
                        Box::new(InsertBlankKeyframeCommand::new(
                            sid,
                            lid,
                            self.current_frame,
                        )),
                        &mut self.project,
                    );
                }
            }
            ShortcutAction::ConvertToSymbol => {
                if !self.tools.selected_ids.is_empty() {
                    let count = self.project.library.symbols.len() + 1;
                    self.inspector_panel.symbol_name_buf =
                        format!("{}_{count}", self.language.t("Symbol", "Simbolo"));
                    self.inspector_panel.symbol_modal_open = true;
                }
            }
            ShortcutAction::DuplicateSelection => {
                if !self.tools.selected_ids.is_empty()
                    && let Some((sid, lid)) = self.active_scene_layer_ids()
                {
                    let layer_idx = self.timeline_panel.active_layer_idx;
                    let before_len = self
                        .project
                        .scenes
                        .get(self.scene_idx)
                        .and_then(|s| s.timeline.layers.get(layer_idx))
                        .and_then(|l| l.keyframe_at(self.current_frame))
                        .and_then(|(_, kf)| kf.content.as_vector())
                        .map(|els| els.len())
                        .unwrap_or(0);
                    let cmd = DuplicateElementsCommand::new(
                        sid,
                        lid,
                        self.current_frame,
                        self.tools.selected_ids.clone(),
                        [24.0, 24.0],
                    );
                    if self.history.execute(Box::new(cmd), &mut self.project).is_ok()
                        && let Some(els) = self
                            .project
                            .scenes
                            .get(self.scene_idx)
                            .and_then(|s| s.timeline.layers.get(layer_idx))
                            .and_then(|l| l.keyframe_at(self.current_frame))
                            .and_then(|(_, kf)| kf.content.as_vector())
                        && els.len() > before_len
                    {
                        self.tools.selected_ids =
                            els[before_len..].iter().map(|e| e.id()).collect();
                        self.status_message = Some(
                            self.language
                                .t("Selection duplicated", "Selección duplicada")
                                .to_string(),
                        );
                    }
                }
            }
            ShortcutAction::CopySelection => {
                if !self.tools.selected_ids.is_empty()
                    && let Some((sid, lid)) = self.active_scene_layer_ids()
                {
                    let layer_idx = self.timeline_panel.active_layer_idx;
                    if let Some(els) = self
                        .project
                        .scenes
                        .get(self.scene_idx)
                        .and_then(|s| s.timeline.layers.get(layer_idx))
                        .and_then(|l| l.keyframe_at(self.current_frame))
                        .and_then(|(_, kf)| kf.content.as_vector())
                    {
                        let copied: Vec<DisplayElement> = els
                            .iter()
                            .filter(|e| self.tools.selected_ids.contains(&e.id()))
                            .cloned()
                            .collect();
                        if !copied.is_empty() {
                            self.clipboard.copy(copied, sid, lid, self.current_frame);
                            self.status_message = Some(
                                self.language
                                    .t("Copied to clipboard", "Copiado al portapapeles")
                                    .to_string(),
                            );
                        }
                    }
                }
            }
            ShortcutAction::CutSelection => {
                if !self.tools.selected_ids.is_empty()
                    && let Some((sid, lid)) = self.active_scene_layer_ids()
                {
                    let layer_idx = self.timeline_panel.active_layer_idx;
                    let locked = self
                        .project
                        .scenes
                        .get(self.scene_idx)
                        .and_then(|s| s.timeline.layers.get(layer_idx))
                        .is_some_and(|l| l.locked);
                    if !locked
                        && let Some(els) = self
                            .project
                            .scenes
                            .get(self.scene_idx)
                            .and_then(|s| s.timeline.layers.get(layer_idx))
                            .and_then(|l| l.keyframe_at(self.current_frame))
                            .and_then(|(_, kf)| kf.content.as_vector())
                    {
                        let (copied, remaining): (Vec<_>, Vec<_>) = els
                            .iter()
                            .cloned()
                            .partition(|e| self.tools.selected_ids.contains(&e.id()));
                        if !copied.is_empty() {
                            self.clipboard.copy(copied, sid, lid, self.current_frame);
                            let cmd = ReplaceKeyframeElementsCommand::new(
                                sid,
                                lid,
                                self.current_frame,
                                remaining,
                            );
                            if self.history.execute(Box::new(cmd), &mut self.project).is_ok() {
                                self.tools.clear_selection();
                                self.status_message = Some(
                                    self.language
                                        .t("Cut to clipboard", "Cortado al portapapeles")
                                        .to_string(),
                                );
                            }
                        }
                    }
                }
            }
            ShortcutAction::Paste | ShortcutAction::PasteInPlace => {
                let in_place = matches!(action, ShortcutAction::PasteInPlace);
                if self.clipboard.has_content()
                    && let Some((sid, lid)) = self.active_scene_layer_ids()
                {
                    let layer_idx = self.timeline_panel.active_layer_idx;
                    let locked = self
                        .project
                        .scenes
                        .get(self.scene_idx)
                        .and_then(|s| s.timeline.layers.get(layer_idx))
                        .is_some_and(|l| l.locked);
                    if !locked {
                        let pasted = self
                            .clipboard
                            .prepare_paste(in_place, sid, lid, self.current_frame);
                        if !pasted.is_empty() {
                            let new_ids: Vec<ElementId> = pasted.iter().map(|e| e.id()).collect();
                            let mut next = self
                                .project
                                .scenes
                                .get(self.scene_idx)
                                .and_then(|s| s.timeline.layers.get(layer_idx))
                                .and_then(|l| l.keyframe_at(self.current_frame))
                                .and_then(|(_, kf)| kf.content.as_vector())
                                .map(|els| els.to_vec())
                                .unwrap_or_default();
                            next.extend(pasted);
                            let cmd = ReplaceKeyframeElementsCommand::new(
                                sid,
                                lid,
                                self.current_frame,
                                next,
                            );
                            if self.history.execute(Box::new(cmd), &mut self.project).is_ok() {
                                self.tools.selected_ids = new_ids;
                                self.tools.selected_segment = None;
                                self.status_message = Some(
                                    if in_place {
                                        self.language.t("Pasted in place", "Pegado in situ")
                                    } else {
                                        self.language.t("Pasted", "Pegado")
                                    }
                                    .to_string(),
                                );
                            }
                        }
                    }
                }
            }
            ShortcutAction::GroupSelection => {
                if self.tools.selected_ids.len() >= 2
                    && let Some((sid, lid)) = self.active_scene_layer_ids()
                {
                    let cmd = GroupElementsCommand::new(
                        sid,
                        lid,
                        self.current_frame,
                        self.tools.selected_ids.clone(),
                    );
                    let gid = cmd.grouped_id();
                    if self.history.execute(Box::new(cmd), &mut self.project).is_ok() {
                        self.tools.select_only(gid);
                        self.status_message = Some(
                            self.language
                                .t("Objects grouped", "Objetos agrupados")
                                .to_string(),
                        );
                    }
                }
            }
            ShortcutAction::UngroupSelection => {
                if !self.tools.selected_ids.is_empty()
                    && let Some((sid, lid)) = self.active_scene_layer_ids()
                {
                    let layer_idx = self.timeline_panel.active_layer_idx;
                    let before_ids: std::collections::HashSet<ElementId> = self
                        .project
                        .scenes
                        .get(self.scene_idx)
                        .and_then(|s| s.timeline.layers.get(layer_idx))
                        .and_then(|l| l.keyframe_at(self.current_frame))
                        .and_then(|(_, kf)| kf.content.as_vector())
                        .map(|els| els.iter().map(|e| e.id()).collect())
                        .unwrap_or_default();
                    let cmd = UngroupElementsCommand::new(
                        sid,
                        lid,
                        self.current_frame,
                        self.tools.selected_ids.clone(),
                    );
                    if self.history.execute(Box::new(cmd), &mut self.project).is_ok() {
                        if let Some(els) = self
                            .project
                            .scenes
                            .get(self.scene_idx)
                            .and_then(|s| s.timeline.layers.get(layer_idx))
                            .and_then(|l| l.keyframe_at(self.current_frame))
                            .and_then(|(_, kf)| kf.content.as_vector())
                        {
                            self.tools.selected_ids = els
                                .iter()
                                .map(|e| e.id())
                                .filter(|id| !before_ids.contains(id))
                                .collect();
                        }
                        self.status_message = Some(
                            self.language
                                .t("Objects ungrouped", "Objetos desagrupados")
                                .to_string(),
                        );
                    }
                }
            }
            ShortcutAction::ToggleObjectDrawing => {
                self.tools.settings.object_drawing = !self.tools.settings.object_drawing;
                self.status_message = Some(
                    if self.tools.settings.object_drawing {
                        self.language
                            .t("Object Drawing: ON (J)", "Dibujo de Objetos: ACTIVO (J)")
                    } else {
                        self.language
                            .t("Merge Drawing: ON (J)", "Dibujo Combinado: ACTIVO (J)")
                    }
                    .to_string(),
                );
            }
            ShortcutAction::BreakApartSymbol => {
                if let Some(primary_id) = self.tools.selected_ids.first().copied()
                    && let Some((sid, lid)) = self.active_scene_layer_ids()
                {
                    let target_el = self
                        .project
                        .scenes
                        .get(self.scene_idx)
                        .and_then(|s| s.timeline.layers.get(self.timeline_panel.active_layer_idx))
                        .and_then(|l| l.keyframe_at(self.current_frame))
                        .and_then(|(_, kf)| kf.content.as_vector())
                        .and_then(|els| els.iter().find(|e| e.id() == primary_id))
                        .cloned();
                    if let Some(DisplayElement::VectorObject(ref group)) = target_el
                        && group.is_drawing_object
                    {
                        if let Some(els) = self
                            .project
                            .scenes
                            .get(self.scene_idx)
                            .and_then(|s| {
                                s.timeline.layers.get(self.timeline_panel.active_layer_idx)
                            })
                            .and_then(|l| l.keyframe_at(self.current_frame))
                            .and_then(|(_, kf)| kf.content.as_vector())
                            .map(|e| e.to_vec())
                        {
                            let mut working: Vec<DisplayElement> = els
                                .into_iter()
                                .filter(|e| e.id() != primary_id)
                                .collect();
                            let affine = group.transform.to_affine();
                            let mut last_ids = Vec::new();
                            for shape in &group.shapes {
                                let mut wp = shape.path.to_kurbo();
                                wp.apply_affine(affine);
                                let (next, ids, _) =
                                    celari_vector::merge_shape_into_keyframe_elements(
                                        &working,
                                        &wp,
                                        shape.fill.clone(),
                                        shape.stroke.clone(),
                                    );
                                working = next;
                                last_ids = ids;
                            }
                            let cmd = ReplaceKeyframeElementsCommand::new(
                                sid,
                                lid,
                                self.current_frame,
                                working,
                            );
                            if self.history.execute(Box::new(cmd), &mut self.project).is_ok() {
                                self.tools.selected_ids = last_ids;
                                self.status_message = Some(
                                    self.language
                                        .t(
                                            "Object broken apart into merged shapes",
                                            "Objeto descompuesto en formas combinadas",
                                        )
                                        .to_string(),
                                );
                            }
                        }
                        return;
                    }
                    if let Some(DisplayElement::Text(text_el)) = target_el {
                        let glyphs = celari_vector::layout_text_to_glyphs(&text_el);
                        let shapes: Vec<celari_model::VectorShape> = glyphs
                            .into_iter()
                            .map(|g| celari_model::VectorShape {
                                id: ElementId::new(),
                                path: celari_model::SerializableBezPath::from(&g.path),
                                fill: Some(celari_model::FillStyle::Solid(text_el.color)),
                                stroke: None,
                                fill_rule: celari_model::FillRule::NonZero,
                            })
                            .collect();
                        if !shapes.is_empty()
                            && let Some(mut els) = self
                                .project
                                .scenes
                                .get(self.scene_idx)
                                .and_then(|s| {
                                    s.timeline.layers.get(self.timeline_panel.active_layer_idx)
                                })
                                .and_then(|l| l.keyframe_at(self.current_frame))
                                .and_then(|(_, kf)| kf.content.as_vector())
                                .map(|e| e.to_vec())
                            && let Some(pos) = els.iter().position(|e| e.id() == primary_id)
                        {
                            let gid = ElementId::new();
                            els[pos] = DisplayElement::VectorObject(celari_model::VectorGroup {
                                id: gid,
                                shapes,
                                transform: text_el.transform,
                                is_drawing_object: false,
                            });
                            let cmd = ReplaceKeyframeElementsCommand::new(
                                sid,
                                lid,
                                self.current_frame,
                                els,
                            );
                            if self.history.execute(Box::new(cmd), &mut self.project).is_ok() {
                                self.tools.select_only(gid);
                                self.status_message = Some(
                                    self.language
                                        .t(
                                            "Text converted to vector outlines",
                                            "Texto convertido a curvas vectoriales",
                                        )
                                        .to_string(),
                                );
                            }
                        }
                        return;
                    }
                    let cmd = BreakApartSymbolInstanceCommand::new(
                        sid,
                        lid,
                        self.current_frame,
                        primary_id,
                    );
                    if self.history.execute(Box::new(cmd), &mut self.project).is_ok() {
                        self.tools.clear_selection();
                        self.status_message = Some(
                            self.language
                                .t(
                                    "Symbol broken apart into editable shapes",
                                    "Símbolo descompuesto en formas editables",
                                )
                                .to_string(),
                        );
                    }
                }
            }
            ShortcutAction::JoinPaths => {
                let fill_on_close = self.tools.settings.build_fill();
                match apply_join_selected_paths(
                    &mut self.project,
                    &mut self.history,
                    self.scene_idx,
                    self.timeline_panel.active_layer_idx,
                    self.current_frame,
                    &mut self.tools.selected_ids,
                    fill_on_close,
                    DEFAULT_JOIN_TOLERANCE_WORLD,
                ) {
                    Some((_, closed)) if closed > 0 => {
                        self.status_message = Some(
                            self.language
                                .t(
                                    "Paths joined and closed into a single shape",
                                    "Trazos unidos y cerrados en una sola forma",
                                )
                                .to_string(),
                        );
                    }
                    Some(_) => {
                        self.status_message = Some(
                            self.language
                                .t(
                                    "Vertices merged into a single path",
                                    "Vértices fusionados en un solo trazo",
                                )
                                .to_string(),
                        );
                    }
                    None => {
                        self.status_message = Some(
                            self.language
                                .t(
                                    "Select 2+ open paths (or an open path with close ends) to join",
                                    "Selecciona 2 o más trazos abiertos (o uno con extremos cercanos) para unir",
                                )
                                .to_string(),
                        );
                    }
                }
            }
            ShortcutAction::BringToFront => {
                apply_arrange_selection(
                    &mut self.project,
                    &mut self.history,
                    self.scene_idx,
                    self.timeline_panel.active_layer_idx,
                    self.current_frame,
                    &self.tools.selected_ids,
                    ArrangeDirection::BringToFront,
                );
            }
            ShortcutAction::BringForward => {
                apply_arrange_selection(
                    &mut self.project,
                    &mut self.history,
                    self.scene_idx,
                    self.timeline_panel.active_layer_idx,
                    self.current_frame,
                    &self.tools.selected_ids,
                    ArrangeDirection::BringForward,
                );
            }
            ShortcutAction::SendBackward => {
                apply_arrange_selection(
                    &mut self.project,
                    &mut self.history,
                    self.scene_idx,
                    self.timeline_panel.active_layer_idx,
                    self.current_frame,
                    &self.tools.selected_ids,
                    ArrangeDirection::SendBackward,
                );
            }
            ShortcutAction::SendToBack => {
                apply_arrange_selection(
                    &mut self.project,
                    &mut self.history,
                    self.scene_idx,
                    self.timeline_panel.active_layer_idx,
                    self.current_frame,
                    &self.tools.selected_ids,
                    ArrangeDirection::SendToBack,
                );
            }
            ShortcutAction::ToggleOnionSkin => {
                self.onion_skin.enabled = !self.onion_skin.enabled;
            }
            ShortcutAction::ToggleGrid => {
                self.tools.snap.show_grid = !self.tools.snap.show_grid;
            }
            ShortcutAction::ToggleRulers => {
                self.tools.snap.show_rulers = !self.tools.snap.show_rulers;
            }
            ShortcutAction::ToggleFocusMode => {
                self.focus_mode = !self.focus_mode;
            }
            ShortcutAction::Undo => {
                if self.history.undo(&mut self.project).is_ok() {
                    self.clamp_active_scene_and_layer();
                    self.stage.coords.set_stage_size(
                        self.project.settings.width,
                        self.project.settings.height,
                    );
                    self.sync_audio_tracks();
                }
            }
            ShortcutAction::Redo => {
                if self.history.redo(&mut self.project).is_ok() {
                    self.clamp_active_scene_and_layer();
                    self.stage.coords.set_stage_size(
                        self.project.settings.width,
                        self.project.settings.height,
                    );
                    self.sync_audio_tracks();
                }
            }
            ShortcutAction::SaveProject => {
                self.save_dialog_or_current();
            }
            ShortcutAction::OpenProject => {
                self.request_project_transition(PendingProjectTransition::OpenProjectDialog);
            }
            ShortcutAction::NewProject => {
                self.request_project_transition(PendingProjectTransition::OpenNewProjectDialog);
            }
            ShortcutAction::DocumentSettings => {
                self.document_dialog
                    .open_for_project(&self.project, self.stage.clip_to_stage);
            }
            ShortcutAction::ToggleScenesPanel => {
                self.scene_panel.toggle();
            }
            ShortcutAction::DeleteSelection => {
                if self.tools.has_active_polyline() {
                    self.tools.pop_polyline_vertex();
                    return;
                }
                if self.tools.has_active_pen() {
                    self.tools.pop_pen_node();
                    return;
                }
                if self.tools.active_tool == ToolKind::Subselection
                    && !self.tools.selected_nodes.is_empty()
                {
                    self.tools.delete_selected_nodes(
                        &mut self.project,
                        &mut self.history,
                        self.scene_idx,
                        self.timeline_panel.active_layer_idx,
                        self.current_frame,
                    );
                    return;
                }
                if let Some((sid, lid)) = self.active_scene_layer_ids() {
                    let ids = std::mem::take(&mut self.tools.selected_ids);
                    for id in ids {
                        let _ = self.history.execute(
                            Box::new(RemoveElementCommand::new(
                                sid,
                                lid,
                                self.current_frame,
                                id,
                            )),
                            &mut self.project,
                        );
                    }
                }
            }
        }
        self.sync_recovery_snapshot();
    }

    /// Executes an action chosen from the Stage right-click context menu.
    pub fn handle_stage_context_action(&mut self, action: StageContextAction) {
        match action {
            StageContextAction::ConvertToSymbol => {
                self.handle_shortcut(ShortcutAction::ConvertToSymbol);
            }
            StageContextAction::DuplicateSelection => {
                self.handle_shortcut(ShortcutAction::DuplicateSelection);
            }
            StageContextAction::CopySelection => {
                self.handle_shortcut(ShortcutAction::CopySelection);
            }
            StageContextAction::CutSelection => {
                self.handle_shortcut(ShortcutAction::CutSelection);
            }
            StageContextAction::Paste => {
                self.handle_shortcut(ShortcutAction::Paste);
            }
            StageContextAction::PasteInPlace => {
                self.handle_shortcut(ShortcutAction::PasteInPlace);
            }
            StageContextAction::GroupSelection => {
                self.handle_shortcut(ShortcutAction::GroupSelection);
            }
            StageContextAction::UngroupSelection => {
                self.handle_shortcut(ShortcutAction::UngroupSelection);
            }
            StageContextAction::FlipSelection(axis) => {
                apply_flip_selection(
                    &mut self.project,
                    &mut self.history,
                    self.scene_idx,
                    self.timeline_panel.active_layer_idx,
                    self.current_frame,
                    &self.tools.selected_ids,
                    axis,
                );
            }
            StageContextAction::CombineBoolean(op) => {
                if apply_boolean_combine(
                    &mut self.project,
                    &mut self.history,
                    self.scene_idx,
                    self.timeline_panel.active_layer_idx,
                    self.current_frame,
                    &mut self.tools.selected_ids,
                    op,
                ) {
                    self.status_message = Some(
                        self.language
                            .t("Boolean operation applied", "Operación booleana aplicada")
                            .to_string(),
                    );
                }
            }
            StageContextAction::SmoothSelection => {
                if apply_smooth_selection(
                    &mut self.project,
                    &mut self.history,
                    self.scene_idx,
                    self.timeline_panel.active_layer_idx,
                    self.current_frame,
                    &self.tools.selected_ids,
                    0.55,
                ) {
                    self.status_message =
                        Some(self.language.t("Path smoothed", "Trazo suavizado").to_string());
                }
            }
            StageContextAction::StraightenSelection => {
                if apply_straighten_selection(
                    &mut self.project,
                    &mut self.history,
                    self.scene_idx,
                    self.timeline_panel.active_layer_idx,
                    self.current_frame,
                    &self.tools.selected_ids,
                ) {
                    self.status_message = Some(
                        self.language
                            .t("Path straightened", "Trazo enderezado")
                            .to_string(),
                    );
                }
            }
            StageContextAction::OptimizeSelection => {
                if let Some((before, after)) = apply_optimize_selection(
                    &mut self.project,
                    &mut self.history,
                    self.scene_idx,
                    self.timeline_panel.active_layer_idx,
                    self.current_frame,
                    &self.tools.selected_ids,
                    1.5,
                ) {
                    self.status_message = Some(match self.language {
                        Language::English => format!("Optimized: {before} → {after} segments"),
                        Language::Spanish => format!("Optimizado: {before} → {after} segmentos"),
                    });
                }
            }
            StageContextAction::ConvertLinesToFills => {
                if apply_convert_lines_to_fills(
                    &mut self.project,
                    &mut self.history,
                    self.scene_idx,
                    self.timeline_panel.active_layer_idx,
                    self.current_frame,
                    &self.tools.selected_ids,
                ) {
                    self.status_message = Some(
                        self.language
                            .t("Converted lines to fills", "Líneas convertidas en relleno")
                            .to_string(),
                    );
                }
            }
            StageContextAction::ExpandFill(delta) => {
                apply_offset_fill_selection(
                    &mut self.project,
                    &mut self.history,
                    self.scene_idx,
                    self.timeline_panel.active_layer_idx,
                    self.current_frame,
                    &self.tools.selected_ids,
                    delta,
                );
            }
            StageContextAction::BreakApartSymbol => {
                self.handle_shortcut(ShortcutAction::BreakApartSymbol);
            }
            StageContextAction::EditSymbolInPlace {
                symbol_id,
                instance_transform,
            } => {
                self.enter_symbol_edit(symbol_id, instance_transform);
            }
            StageContextAction::ImportSvg => {
                self.import_svg_dialog();
            }
            StageContextAction::JoinPaths => {
                self.handle_shortcut(ShortcutAction::JoinPaths);
            }
            StageContextAction::DeleteSelection => {
                self.handle_shortcut(ShortcutAction::DeleteSelection);
            }
            StageContextAction::SelectTool(tool) => {
                self.handle_shortcut(ShortcutAction::SelectTool(tool));
            }
            StageContextAction::InsertKeyframe => {
                self.handle_shortcut(ShortcutAction::InsertKeyframe);
            }
            StageContextAction::InsertBlankKeyframe => {
                self.handle_shortcut(ShortcutAction::InsertBlankKeyframe);
            }
            StageContextAction::ToggleOnionSkin => {
                self.handle_shortcut(ShortcutAction::ToggleOnionSkin);
            }
            StageContextAction::ImportBackgroundImage => {
                self.import_bitmap_as_role_dialog(ImagePlacementRole::Background);
            }
            StageContextAction::ImportGuideImage => {
                self.import_bitmap_as_role_dialog(ImagePlacementRole::Guide);
            }
            StageContextAction::OpenDocumentSettings => {
                self.document_dialog
                    .open_for_project(&self.project, self.stage.clip_to_stage);
            }
            StageContextAction::FillSelectionWithCurrentColor
            | StageContextAction::ClearSelectionFill => {
                let is_fill = matches!(action, StageContextAction::FillSelectionWithCurrentColor);
                let Some((sid, lid)) = self.active_scene_layer_ids() else {
                    return;
                };
                let layer_idx = self.timeline_panel.active_layer_idx;
                let targets: Vec<(
                    celari_model::ElementId,
                    celari_model::ElementId,
                    Option<celari_model::StrokeStyle>,
                )> = self
                    .project
                    .scenes
                    .get(self.scene_idx)
                    .and_then(|s| s.timeline.layers.get(layer_idx))
                    .and_then(|l| l.keyframe_at(self.current_frame))
                    .and_then(|(_, kf)| kf.content.as_vector())
                    .map(|els| {
                        els.iter()
                            .filter(|e| self.tools.selected_ids.contains(&e.id()))
                            .filter_map(|e| match e {
                                DisplayElement::VectorObject(g) => Some(g),
                                _ => None,
                            })
                            .flat_map(|g| {
                                g.shapes
                                    .iter()
                                    .map(move |s| (g.id, s.id, s.stroke.clone()))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let next_fill = is_fill.then_some(FillStyle::Solid(self.tools.settings.fill_color));
                for (gid, sh_id, cur_stroke) in targets {
                    let cmd = UpdateShapeStyleCommand::new(
                        sid,
                        lid,
                        self.current_frame,
                        gid,
                        sh_id,
                        next_fill.clone(),
                        cur_stroke,
                    );
                    let _ = self.history.execute(Box::new(cmd), &mut self.project);
                }
            }
            StageContextAction::StrokeSelectionWithCurrentColor
            | StageContextAction::ClearSelectionStroke => {
                let apply_stroke =
                    matches!(action, StageContextAction::StrokeSelectionWithCurrentColor);
                let Some((sid, lid)) = self.active_scene_layer_ids() else {
                    return;
                };
                let layer_idx = self.timeline_panel.active_layer_idx;
                let targets: Vec<(
                    celari_model::ElementId,
                    celari_model::ElementId,
                    Option<FillStyle>,
                    Option<celari_model::StrokeStyle>,
                )> = self
                    .project
                    .scenes
                    .get(self.scene_idx)
                    .and_then(|s| s.timeline.layers.get(layer_idx))
                    .and_then(|l| l.keyframe_at(self.current_frame))
                    .and_then(|(_, kf)| kf.content.as_vector())
                    .map(|els| {
                        els.iter()
                            .filter(|e| self.tools.selected_ids.contains(&e.id()))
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
                for (gid, sh_id, cur_fill, cur_stroke) in targets {
                    let next_stroke = if apply_stroke {
                        let mut st = cur_stroke.unwrap_or_else(|| {
                            self.tools.settings.build_stroke().unwrap_or_else(|| {
                                celari_model::StrokeStyle::new(
                                    self.tools.settings.stroke_color,
                                    3.0,
                                )
                            })
                        });
                        st.color = self.tools.settings.stroke_color;
                        Some(st)
                    } else {
                        None
                    };
                    let cmd = UpdateShapeStyleCommand::new(
                        sid,
                        lid,
                        self.current_frame,
                        gid,
                        sh_id,
                        cur_fill,
                        next_stroke,
                    );
                    let _ = self.history.execute(Box::new(cmd), &mut self.project);
                }
            }
            StageContextAction::SetSegmentStrokeColor { target, color } => {
                let Some((sid, lid)) = self.active_scene_layer_ids() else {
                    return;
                };
                let layer_idx = self.timeline_panel.active_layer_idx;
                let found = self
                    .project
                    .scenes
                    .get(self.scene_idx)
                    .and_then(|s| s.timeline.layers.get(layer_idx))
                    .and_then(|l| l.keyframe_at(self.current_frame))
                    .and_then(|(_, kf)| kf.content.as_vector())
                    .and_then(|els| {
                        els.iter().find_map(|e| match e {
                            DisplayElement::VectorObject(g) if g.id == target.group_id => g
                                .shapes
                                .iter()
                                .find(|s| s.id == target.shape_id)
                                .map(|s| (s.fill.clone(), s.stroke.clone())),
                            _ => None,
                        })
                    });
                if let Some((cur_fill, cur_stroke)) = found {
                    let mut st = cur_stroke.unwrap_or_else(|| {
                        self.tools.settings.build_stroke().unwrap_or_else(|| {
                            celari_model::StrokeStyle::new(self.tools.settings.stroke_color, 3.0)
                        })
                    });
                    st.set_segment_color(target.segment_index, color);
                    let cmd = UpdateShapeStyleCommand::new(
                        sid,
                        lid,
                        self.current_frame,
                        target.group_id,
                        target.shape_id,
                        cur_fill,
                        Some(st),
                    );
                    let _ = self.history.execute(Box::new(cmd), &mut self.project);
                }
            }
            StageContextAction::ResetSegmentStrokeColor { target } => {
                let Some((sid, lid)) = self.active_scene_layer_ids() else {
                    return;
                };
                let layer_idx = self.timeline_panel.active_layer_idx;
                let found = self
                    .project
                    .scenes
                    .get(self.scene_idx)
                    .and_then(|s| s.timeline.layers.get(layer_idx))
                    .and_then(|l| l.keyframe_at(self.current_frame))
                    .and_then(|(_, kf)| kf.content.as_vector())
                    .and_then(|els| {
                        els.iter().find_map(|e| match e {
                            DisplayElement::VectorObject(g) if g.id == target.group_id => g
                                .shapes
                                .iter()
                                .find(|s| s.id == target.shape_id)
                                .map(|s| (s.fill.clone(), s.stroke.clone())),
                            _ => None,
                        })
                    });
                if let Some((cur_fill, Some(mut st))) = found {
                    st.clear_segment_color(target.segment_index);
                    let cmd = UpdateShapeStyleCommand::new(
                        sid,
                        lid,
                        self.current_frame,
                        target.group_id,
                        target.shape_id,
                        cur_fill,
                        Some(st),
                    );
                    let _ = self.history.execute(Box::new(cmd), &mut self.project);
                }
            }
            StageContextAction::CloseSelectedPaths => {
                let Some((sid, lid)) = self.active_scene_layer_ids() else {
                    return;
                };
                let layer_idx = self.timeline_panel.active_layer_idx;
                let Some(mut updated) = self
                    .project
                    .scenes
                    .get(self.scene_idx)
                    .and_then(|s| s.timeline.layers.get(layer_idx))
                    .and_then(|l| l.keyframe_at(self.current_frame))
                    .and_then(|(_, kf)| kf.content.as_vector())
                    .map(|els| els.to_vec())
                else {
                    return;
                };
                let mut changed = false;
                for el in &mut updated {
                    if !self.tools.selected_ids.contains(&el.id()) {
                        continue;
                    }
                    if let DisplayElement::VectorObject(g) = el {
                        for shape in &mut g.shapes {
                            let is_closed = shape
                                .path
                                .elements
                                .iter()
                                .any(|e| matches!(e, PathElement::ClosePath));
                            if !is_closed && shape.path.elements.len() >= 3 {
                                shape.path.elements.push(PathElement::ClosePath);
                                if shape.fill.is_none() && self.tools.settings.use_fill {
                                    shape.fill =
                                        Some(FillStyle::Solid(self.tools.settings.fill_color));
                                }
                                changed = true;
                            }
                        }
                    }
                }
                if changed {
                    let cmd = ReplaceKeyframeElementsCommand::new(
                        sid,
                        lid,
                        self.current_frame,
                        updated,
                    );
                    let _ = self.history.execute(Box::new(cmd), &mut self.project);
                }
            }
            StageContextAction::BringToFront => {
                self.handle_shortcut(ShortcutAction::BringToFront);
            }
            StageContextAction::BringForward => {
                self.handle_shortcut(ShortcutAction::BringForward);
            }
            StageContextAction::SendBackward => {
                self.handle_shortcut(ShortcutAction::SendBackward);
            }
            StageContextAction::SendToBack => {
                self.handle_shortcut(ShortcutAction::SendToBack);
            }
            StageContextAction::InstantiateSymbolAt {
                symbol_id,
                world_pos,
            } => {
                let Some((sid, lid)) = self.active_scene_layer_ids() else {
                    return;
                };
                let sym_name = self
                    .project
                    .library
                    .symbols
                    .get(&symbol_id)
                    .map(|s| s.name.clone())
                    .unwrap_or_else(|| self.language.t("Symbol", "Símbolo").to_string());
                let inst = SymbolInstance {
                    id: celari_model::ElementId::new(),
                    symbol_id,
                    transform: Transform2D {
                        x: world_pos.x,
                        y: world_pos.y,
                        ..Transform2D::IDENTITY
                    },
                    color_effect: ColorEffect::default(),
                    playback: SymbolPlayback::Loop,
                    first_frame: 0,
                    blend_mode: BlendMode::Normal,
                };
                let inst_id = inst.id;
                let cmd = AddElementCommand::new(
                    sid,
                    lid,
                    self.current_frame,
                    DisplayElement::SymbolInstance(inst),
                );
                if self.history.execute(Box::new(cmd), &mut self.project).is_ok() {
                    self.tools.select_only(inst_id);
                    self.tools.active_tool = ToolKind::Selection;
                    self.status_message = Some(match self.language {
                        Language::English => format!("Instance of '{sym_name}' placed"),
                        Language::Spanish => format!("Instancia de '{sym_name}' colocada"),
                    });
                }
            }
        }
        self.sync_recovery_snapshot();
    }

    /// Places a Library item (Symbol or Bitmap) dropped onto the Stage at `world_pos`.
    pub fn drop_library_item_at(&mut self, item: LibraryDragItem, world_pos: kurbo::Point) {
        match item {
            LibraryDragItem::Symbol { symbol_id, .. } => {
                self.handle_stage_context_action(StageContextAction::InstantiateSymbolAt {
                    symbol_id,
                    world_pos,
                });
            }
            LibraryDragItem::Bitmap {
                asset_id,
                name,
                width,
                height,
                ..
            } => {
                let Some((sid, lid)) = self.active_scene_layer_ids() else {
                    return;
                };
                let bmp = BitmapInstance {
                    id: celari_model::ElementId::new(),
                    asset_id,
                    transform: Transform2D {
                        x: world_pos.x - f64::from(width) * 0.5,
                        y: world_pos.y - f64::from(height) * 0.5,
                        ..Transform2D::IDENTITY
                    },
                    color_effect: ColorEffect::default(),
                    blend_mode: BlendMode::Normal,
                };
                let bmp_id = bmp.id;
                let cmd = AddElementCommand::new(
                    sid,
                    lid,
                    self.current_frame,
                    DisplayElement::BitmapInstance(bmp),
                );
                if self.history.execute(Box::new(cmd), &mut self.project).is_ok() {
                    self.tools.select_only(bmp_id);
                    self.tools.active_tool = ToolKind::Selection;
                    self.status_message = Some(match self.language {
                        Language::English => format!("Image '{name}' placed on stage"),
                        Language::Spanish => format!("Imagen '{name}' colocada en el escenario"),
                    });
                }
                self.sync_recovery_snapshot();
            }
        }
    }

    fn clamp_active_scene_and_layer(&mut self) {
        let max_scene = self.project.scenes.len().saturating_sub(1);
        if self.scene_idx > max_scene {
            self.scene_idx = max_scene;
        }
        let max_layer = self
            .project
            .scenes
            .get(self.scene_idx)
            .map(|s| s.timeline.layers.len().saturating_sub(1))
            .unwrap_or(0);
        if self.timeline_panel.active_layer_idx > max_layer {
            self.timeline_panel.active_layer_idx = max_layer;
        }
    }

    /// Executes a Scene Manager / Edit Bar action (switch, add, duplicate, rename, reorder, delete).
    pub fn handle_scene_action(&mut self, action: ScenePanelAction) {
        self.pause_playback();
        self.tools.cancel_polyline();
        self.tools.clear_selection();

        match action {
            ScenePanelAction::SelectScene(idx) => {
                if idx < self.project.scenes.len() {
                    self.scene_idx = idx;
                    self.current_frame = 0;
                    self.timeline_panel.active_layer_idx = 0;
                    self.sync_audio_tracks();
                    self.status_message = Some(format!(
                        "{}: {}",
                        self.language.t("Active scene", "Escena activa"),
                        self.project.scenes[idx].name
                    ));
                }
            }
            ScenePanelAction::AddScene => {
                let mut n = self.project.scenes.len() + 1;
                let scene_word = self.language.t("Scene", "Escena");
                let mut name = format!("{scene_word} {n}");
                while self.project.scenes.iter().any(|s| s.name == name) {
                    n += 1;
                    name = format!("{scene_word} {n}");
                }
                let insert_at = self.scene_idx + 1;
                let cmd = AddSceneCommand::new(name.clone(), insert_at);
                if self.history.execute(Box::new(cmd), &mut self.project).is_ok() {
                    self.scene_idx = insert_at.min(self.project.scenes.len().saturating_sub(1));
                    self.current_frame = 0;
                    self.timeline_panel.active_layer_idx = 0;
                    self.sync_audio_tracks();
                    self.sync_recovery_snapshot();
                    self.status_message = Some(match self.language {
                        Language::English => format!("Scene '{name}' created"),
                        Language::Spanish => format!("Escena '{name}' creada"),
                    });
                }
            }
            ScenePanelAction::DuplicateScene(src_idx) => {
                if let Some(src) = self.project.scenes.get(src_idx) {
                    let base = src.name.clone();
                    let copy_word = self.language.t("copy", "copia");
                    let mut copy_name = format!("{base} ({copy_word})");
                    let mut k = 2usize;
                    while self.project.scenes.iter().any(|s| s.name == copy_name) {
                        copy_name = format!("{base} ({copy_word} {k})");
                        k += 1;
                    }
                    let cmd = DuplicateSceneCommand::new(src_idx, copy_name.clone());
                    if self.history.execute(Box::new(cmd), &mut self.project).is_ok() {
                        self.scene_idx = (src_idx + 1).min(self.project.scenes.len().saturating_sub(1));
                        self.current_frame = 0;
                        self.timeline_panel.active_layer_idx = 0;
                        self.sync_audio_tracks();
                        self.sync_recovery_snapshot();
                        self.status_message = Some(match self.language {
                            Language::English => format!("Scene '{copy_name}' duplicated"),
                            Language::Spanish => format!("Escena '{copy_name}' duplicada"),
                        });
                    }
                }
            }
            ScenePanelAction::DeleteScene(idx) => {
                if self.project.scenes.len() <= 1 {
                    self.status_message = Some(
                        self.language
                            .t("Cannot delete the only scene", "No se puede eliminar la única escena")
                            .to_string(),
                    );
                    return;
                }
                let removed_name = self
                    .project
                    .scenes
                    .get(idx)
                    .map(|s| s.name.clone())
                    .unwrap_or_default();
                let cmd = DeleteSceneCommand::new(idx);
                if self.history.execute(Box::new(cmd), &mut self.project).is_ok() {
                    if self.scene_idx >= self.project.scenes.len() {
                        self.scene_idx = self.project.scenes.len().saturating_sub(1);
                    }
                    self.current_frame = 0;
                    self.clamp_active_scene_and_layer();
                    self.sync_audio_tracks();
                    self.sync_recovery_snapshot();
                    self.status_message = Some(match self.language {
                        Language::English => format!("Scene '{removed_name}' deleted"),
                        Language::Spanish => format!("Escena '{removed_name}' eliminada"),
                    });
                }
            }
            ScenePanelAction::RenameScene { index, new_name } => {
                let cmd = RenameSceneCommand::new(index, new_name.clone());
                if self.history.execute(Box::new(cmd), &mut self.project).is_ok() {
                    self.sync_recovery_snapshot();
                    self.status_message = Some(match self.language {
                        Language::English => format!("Scene renamed to '{new_name}'"),
                        Language::Spanish => format!("Escena renombrada a '{new_name}'"),
                    });
                }
            }
            ScenePanelAction::ReorderScene { from, to } => {
                let cmd = ReorderSceneCommand::new(from, to);
                if self.history.execute(Box::new(cmd), &mut self.project).is_ok() {
                    if self.scene_idx == from {
                        self.scene_idx = to;
                    } else if from < self.scene_idx && to >= self.scene_idx {
                        self.scene_idx = self.scene_idx.saturating_sub(1);
                    } else if from > self.scene_idx && to <= self.scene_idx {
                        self.scene_idx = (self.scene_idx + 1).min(self.project.scenes.len() - 1);
                    }
                    self.sync_recovery_snapshot();
                }
            }
        }
    }

    pub fn open_external_library_dialog(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter(
                self.language
                    .t("Celari Library or Project", "Biblioteca o Proyecto Celari"),
                &["clrlib", "clr"],
            )
            .pick_file()
        {
            if let Err(err) = self.open_external_library_from_path(&path) {
                self.status_message = Some(format!(
                    "{}: {err}",
                    self.language
                        .t("Failed to open external library", "Error al abrir biblioteca externa")
                ));
            }
        }
    }

    /// Loads a `.clr` or `.clrlib` master library file for browsing and Authortime Sharing.
    pub fn open_external_library_from_path(
        &mut self,
        path: &Path,
    ) -> Result<ExternalLibraryId, String> {
        let (master_project, master_assets) =
            load_project(path).map_err(|e| e.to_string())?;

        let stored_path = make_relative_library_path(self.project_path.as_deref(), path);
        let name = if !master_project.metadata.title.trim().is_empty()
            && master_project.metadata.title != "Untitled"
        {
            master_project.metadata.title.clone()
        } else {
            path.file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or_else(|| self.language.t("Master Library", "Biblioteca Maestra"))
                .to_string()
        };

        // Reuse existing ExternalLibraryId if already registered in project or open list.
        let lib_id = self
            .project
            .library
            .external_libraries
            .iter()
            .find(|l| l.path == stored_path)
            .map(|l| l.id)
            .or_else(|| {
                self.external_libraries
                    .iter()
                    .find(|l| l.stored_path == stored_path || l.resolved_path == path)
                    .map(|l| l.id)
            })
            .unwrap_or_else(ExternalLibraryId::new);

        let mut bitmaps = HashMap::new();
        for (&bmp_id, raw) in &master_assets.images {
            if let Ok((_, _, img_data)) = decode_image_bytes(raw) {
                bitmaps.insert(bmp_id, img_data);
            }
        }

        let loaded = LoadedExternalLibrary {
            id: lib_id,
            name: name.clone(),
            resolved_path: path.to_path_buf(),
            stored_path,
            project: master_project,
            assets: master_assets,
            bitmaps,
        };

        if let Some(existing) = self.external_libraries.iter_mut().find(|l| l.id == lib_id) {
            *existing = loaded;
        } else {
            self.external_libraries.push(loaded);
        }

        self.inspector_panel.active_tab = crate::inspector::InspectorTab::Biblioteca;
        self.inspector_panel.library_source = LibraryViewSource::External(lib_id);
        self.status_message = Some(match self.language {
            Language::English => format!("External library '{name}' opened"),
            Language::Spanish => format!("Biblioteca externa '{name}' abierta"),
        });
        Ok(lib_id)
    }

    pub fn save_library_master_dialog(&mut self) {
        if let Some(mut path) = rfd::FileDialog::new()
            .add_filter(
                self.language
                    .t("Celari Master Library", "Biblioteca Maestra Celari"),
                &["clrlib"],
            )
            .set_file_name(self.language.t("master_library.clrlib", "biblioteca_maestra.clrlib"))
            .save_file()
        {
            if path.extension().is_none() {
                path.set_extension("clrlib");
            }
            if let Err(err) = self.save_library_master_to_path(&path) {
                self.status_message = Some(format!(
                    "{}: {err}",
                    self.language
                        .t("Failed to save master library", "Error al guardar biblioteca maestra")
                ));
            }
        }
    }

    pub fn save_library_master_to_path(&mut self, path: &Path) -> Result<(), String> {
        save_library_master(path, &self.project, &self.assets).map_err(|e| e.to_string())?;
        self.status_message = Some(match self.language {
            Language::English => format!("Master library saved to {}", path.display()),
            Language::Spanish => format!("Biblioteca maestra guardada en {}", path.display()),
        });
        Ok(())
    }

    /// Imports a symbol (and its nested dependencies) from an opened external master library.
    pub fn import_external_symbol(
        &mut self,
        lib_id: ExternalLibraryId,
        source_symbol_id: SymbolId,
        linked: bool,
        instantiate: bool,
    ) -> Result<SymbolId, String> {
        let ext = self
            .external_libraries
            .iter()
            .find(|l| l.id == lib_id)
            .ok_or_else(|| {
                self.language
                    .t("External library not found", "Biblioteca externa no encontrada")
                    .to_string()
            })?;
        let lib_ref = ExternalLibraryRef {
            id: ext.id,
            name: ext.name.clone(),
            path: ext.stored_path.clone(),
        };
        let master_library = ext.project.library.clone();
        let master_images = ext.assets.images.clone();

        let mut cmd = ImportExternalSymbolCommand::new(
            lib_ref,
            master_library,
            source_symbol_id,
            linked,
        );
        cmd.execute(&mut self.project)
            .map_err(|e| e.to_string())?;
        let report = cmd.report.clone();
        // Undo the temporary direct execute and run through CommandHistory so Ctrl+Z works cleanly.
        let _ = cmd.undo(&mut self.project);
        self.history
            .execute(Box::new(cmd), &mut self.project)
            .map_err(|e| e.to_string())?;

        // Copy raw bytes & decode any newly imported bitmap dependencies.
        for bmp_id in &report.imported_bitmap_ids {
            if let Some(raw) = master_images.get(bmp_id) {
                self.assets.images.insert(*bmp_id, raw.clone());
                if let Ok((_, _, img_data)) = decode_image_bytes(raw) {
                    self.bitmaps.insert(*bmp_id, img_data);
                }
            }
        }

        let local_sym_id = report
            .resolved_root_symbol_id
            .ok_or_else(|| {
                self.language
                    .t(
                        "Could not resolve imported symbol",
                        "No se pudo resolver el símbolo importado",
                    )
                    .to_string()
            })?;
        let sym_name = self
            .project
            .library
            .symbols
            .get(&local_sym_id)
            .map(|s| s.name.clone())
            .unwrap_or_else(|| self.language.t("Symbol", "Símbolo").to_string());

        if instantiate && let Some((sid, lid)) = self.active_scene_layer_ids() {
            let inst = SymbolInstance {
                id: celari_model::ElementId::new(),
                symbol_id: local_sym_id,
                transform: Transform2D {
                    x: f64::from(self.project.settings.width) * 0.5,
                    y: f64::from(self.project.settings.height) * 0.5,
                    ..Transform2D::IDENTITY
                },
                color_effect: ColorEffect::default(),
                playback: SymbolPlayback::Loop,
                first_frame: 0,
                blend_mode: BlendMode::Normal,
            };
            let inst_id = inst.id;
            let place_cmd = AddElementCommand::new(
                sid,
                lid,
                self.current_frame,
                DisplayElement::SymbolInstance(inst),
            );
            if self
                .history
                .execute(Box::new(place_cmd), &mut self.project)
                .is_ok()
            {
                self.tools.select_only(inst_id);
                self.tools.active_tool = ToolKind::Selection;
            }
        }

        self.sync_recovery_snapshot();
        self.status_message = Some(match self.language {
            Language::English => format!(
                "Symbol '{sym_name}' imported ({} symbols, {} swatches)",
                report.symbols_imported_or_updated, report.swatches_imported_or_updated
            ),
            Language::Spanish => format!(
                "Símbolo '{sym_name}' importado ({} símbolos, {} colores)",
                report.symbols_imported_or_updated, report.swatches_imported_or_updated
            ),
        });
        Ok(local_sym_id)
    }

    /// Imports all color swatches from an opened external master library.
    pub fn import_external_palette(
        &mut self,
        lib_id: ExternalLibraryId,
        linked: bool,
    ) -> Result<usize, String> {
        let ext = self
            .external_libraries
            .iter()
            .find(|l| l.id == lib_id)
            .ok_or_else(|| {
                self.language
                    .t("External library not found", "Biblioteca externa no encontrada")
                    .to_string()
            })?;
        let lib_ref = ExternalLibraryRef {
            id: ext.id,
            name: ext.name.clone(),
            path: ext.stored_path.clone(),
        };
        let count = ext.project.library.swatches.len();
        let cmd = ImportExternalPaletteCommand::new(lib_ref, ext.project.library.clone(), linked);
        self.history
            .execute(Box::new(cmd), &mut self.project)
            .map_err(|e| e.to_string())?;
        self.sync_recovery_snapshot();
        Ok(count)
    }

    /// Reloads referenced master library files from disk and syncs linked symbols & swatches in place.
    pub fn sync_external_libraries(
        &mut self,
        only_symbol_id: Option<SymbolId>,
    ) -> Result<(usize, usize), String> {
        let target_lib_ids: Vec<ExternalLibraryId> = if let Some(sym_id) = only_symbol_id {
            self.project
                .library
                .symbols
                .get(&sym_id)
                .and_then(|s| s.source_link.as_ref())
                .map(|l| vec![l.library_id])
                .unwrap_or_default()
        } else {
            self.project
                .library
                .external_libraries
                .iter()
                .map(|l| l.id)
                .collect()
        };

        let mut total_syms = 0usize;
        let mut total_swatches = 0usize;

        for lib_id in target_lib_ids {
            let Some(lib_ref) = self.project.library.external_library(lib_id).cloned() else {
                continue;
            };
            let resolved = resolve_library_path(self.project_path.as_deref(), &lib_ref.path);
            let (master_project, master_assets) = load_project(&resolved).map_err(|e| {
                match self.language {
                    Language::English => format!(
                        "Could not read master library '{}' ({}): {e}",
                        lib_ref.name,
                        resolved.display()
                    ),
                    Language::Spanish => format!(
                        "No se pudo leer la biblioteca maestra '{}' ({}): {e}",
                        lib_ref.name,
                        resolved.display()
                    ),
                }
            })?;

            let mut cmd = SyncExternalLibraryCommand::new(
                lib_id,
                master_project.library.clone(),
                only_symbol_id,
            );
            cmd.execute(&mut self.project).map_err(|e| e.to_string())?;
            let report = cmd.report.clone();
            let _ = cmd.undo(&mut self.project);
            self.history
                .execute(Box::new(cmd), &mut self.project)
                .map_err(|e| e.to_string())?;

            for bmp_id in &report.imported_bitmap_ids {
                if let Some(raw) = master_assets.images.get(bmp_id) {
                    self.assets.images.insert(*bmp_id, raw.clone());
                    if let Ok((_, _, img_data)) = decode_image_bytes(raw) {
                        self.bitmaps.insert(*bmp_id, img_data);
                    }
                }
            }

            // Refresh open external library cache if currently open.
            if let Some(open_lib) = self.external_libraries.iter_mut().find(|l| l.id == lib_id) {
                open_lib.project = master_project;
                open_lib.assets = master_assets;
            }

            total_syms += report.symbols_imported_or_updated;
            total_swatches += report.swatches_imported_or_updated;
        }

        self.sync_recovery_snapshot();
        Ok((total_syms, total_swatches))
    }

    /// Removes the external link on a symbol, making it an independent local copy.
    pub fn unlink_symbol(&mut self, sym_id: SymbolId) {
        let name = self
            .project
            .library
            .symbols
            .get(&sym_id)
            .map(|s| s.name.clone())
            .unwrap_or_default();
        if self
            .history
            .execute(Box::new(UnlinkSymbolCommand::new(sym_id)), &mut self.project)
            .is_ok()
        {
            self.sync_recovery_snapshot();
            self.status_message = Some(match self.language {
                Language::English => format!("Symbol '{name}' unlinked (now local)"),
                Language::Spanish => format!("Símbolo '{name}' desvinculado (ahora es local)"),
            });
        }
    }

    pub fn new_project(&mut self) {
        self.pause_playback();
        self.has_active_project = true;
        self.project = Project::new_default();
        self.assets = AssetStore::new();
        self.history.clear();
        self.symbol_edit_stack.clear();
        self.project_path = None;
        self.scene_idx = 0;
        self.current_frame = 0;
        self.timeline_panel.active_layer_idx = 0;
        self.tools.clear_selection();
        self.audio_sources.clear();
        self.waveforms.clear();
        self.bitmaps.clear();
        self.stage
            .coords
            .set_stage_size(self.project.settings.width, self.project.settings.height);
        self.stage.has_fitted_initially = false;
        self.welcome_state.error = None;
        self.sync_audio_tracks();
        self.sync_recovery_snapshot();
        self.status_message = Some(
            self.language
                .t("New project created", "Nuevo proyecto creado")
                .to_string(),
        );
    }

    /// Creates and activates a new project using the settings chosen in the New Project dialog.
    pub fn create_project_with_settings(
        &mut self,
        settings: StageSettings,
        metadata: ProjectMetadata,
        clip_to_stage: bool,
    ) {
        self.pause_playback();
        let mut project = Project::new_default();
        project.settings = settings;
        project.metadata = metadata;
        self.has_active_project = true;
        self.project = project;
        self.assets = AssetStore::new();
        self.history.clear();
        self.symbol_edit_stack.clear();
        self.project_path = None;
        self.scene_idx = 0;
        self.current_frame = 0;
        self.timeline_panel.active_layer_idx = 0;
        self.tools.clear_selection();
        self.audio_sources.clear();
        self.waveforms.clear();
        self.bitmaps.clear();
        self.stage.clip_to_stage = clip_to_stage;
        self.stage
            .coords
            .set_stage_size(self.project.settings.width, self.project.settings.height);
        self.stage.has_fitted_initially = false;
        self.welcome_state.error = None;
        self.sync_audio_tracks();
        self.sync_recovery_snapshot();
        self.status_message = Some(
            self.language
                .t("New project created", "Nuevo proyecto creado")
                .to_string(),
        );
    }

    /// Loads the built-in 24-frame bouncing-ball demo project into the editor.
    pub fn open_demo_project(&mut self) {
        self.pause_playback();
        let project = build_demo_project(self.language);
        self.has_active_project = true;
        self.project = project;
        self.assets = AssetStore::new();
        self.history.clear();
        self.symbol_edit_stack.clear();
        self.project_path = None;
        self.scene_idx = 0;
        self.current_frame = 0;
        self.timeline_panel.active_layer_idx = 0;
        self.tools.clear_selection();
        self.audio_sources.clear();
        self.waveforms.clear();
        self.bitmaps.clear();
        self.stage
            .coords
            .set_stage_size(self.project.settings.width, self.project.settings.height);
        self.stage.has_fitted_initially = false;
        self.welcome_state.error = None;
        self.sync_audio_tracks();
        self.sync_recovery_snapshot();
        self.status_message = Some(
            self.language
                .t("Demo project opened", "Proyecto demo abierto")
                .to_string(),
        );
    }

    /// Closes the current project and returns to the Welcome / Recent Projects screen.
    pub fn close_project_to_welcome(&mut self) {
        self.pause_playback();
        self.has_active_project = false;
        self.project_path = None;
        self.history.clear();
        self.scene_idx = 0;
        self.current_frame = 0;
        self.timeline_panel.active_layer_idx = 0;
        self.tools.clear_selection();
        self.scene_panel.open = false;
        self.export_dialog.open = false;
        self.active_library_drag = None;
        self.pending_dropped_bitmap = None;
        self.status_message = None;
        self.sync_recovery_snapshot();
    }

    /// Returns `true` if the active project or any parent symbol-edit stack has unsaved edits.
    pub fn has_unsaved_changes(&self) -> bool {
        self.has_active_project
            && (self.history.is_dirty()
                || self
                    .symbol_edit_stack
                    .iter()
                    .any(|e| e.parent_history.is_dirty()))
    }

    /// Requests closing the application window, confirming first if there are unsaved changes.
    pub fn request_quit(&mut self, ctx: &egui::Context) {
        if self.has_unsaved_changes() {
            self.pending_transition = Some(PendingProjectTransition::QuitApp);
        } else {
            self.allow_close = true;
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    }

    /// Requests a project navigation transition, prompting if there are unsaved changes.
    pub fn request_project_transition(&mut self, transition: PendingProjectTransition) {
        if self.has_unsaved_changes() {
            self.pending_transition = Some(transition);
        } else {
            self.execute_project_transition(transition);
        }
    }

    fn execute_project_transition(&mut self, transition: PendingProjectTransition) {
        match transition {
            PendingProjectTransition::GoWelcome => self.close_project_to_welcome(),
            PendingProjectTransition::OpenNewProjectDialog => {
                self.document_dialog.open_for_new_project_with_defaults(
                    self.language,
                    self.prefs.default_new_width,
                    self.prefs.default_new_height,
                    self.prefs.default_new_fps_num,
                    self.prefs.default_new_fps_den,
                    self.prefs.clip_to_stage_on_start,
                );
            }
            PendingProjectTransition::OpenProjectDialog => self.open_project_dialog(),
            PendingProjectTransition::OpenRecentPath(path) => {
                if let Err(err) = self.load_from_path(&path) {
                    let message = format!(
                        "{}: {err}",
                        self.language.t("Failed to open", "Error al abrir")
                    );
                    self.welcome_state.error = Some(WelcomeError {
                        message: message.clone(),
                        failed_path: Some(path),
                    });
                    self.status_message = Some(message);
                }
            }
            PendingProjectTransition::OpenDemoProject => self.open_demo_project(),
            PendingProjectTransition::QuitApp => {
                self.allow_close = true;
            }
        }
    }

    pub fn save_to_path(&mut self, path: &Path) -> Result<(), String> {
        let project_to_save = self.clean_project_for_serialization();
        save_project(path, &project_to_save, &self.assets).map_err(|e| e.to_string())?;
        self.history.mark_saved();
        for entry in &mut self.symbol_edit_stack {
            entry.parent_history.mark_saved();
        }
        self.project_path = Some(path.to_path_buf());
        self.recent_projects.record_project(path, &project_to_save);
        self.sync_recovery_snapshot();
        self.status_message = Some(format!(
            "{} {}",
            self.language.t("Saved to", "Guardado en"),
            path.display()
        ));
        Ok(())
    }

    pub fn is_editing_symbol(&self) -> bool {
        !self.symbol_edit_stack.is_empty()
    }

    /// Enters in-place editing mode for `symbol_id` by opening its timeline in a scratch scene.
    pub fn enter_symbol_edit(
        &mut self,
        symbol_id: SymbolId,
        instance_transform: celari_model::Transform2D,
    ) {
        let Some(sym) = self.project.library.symbols.get(&symbol_id).cloned() else {
            return;
        };
        let scratch_scene_id = celari_model::SceneId::new();
        let scratch_scene = celari_model::Scene {
            id: scratch_scene_id,
            name: format!("Symbol: {}", sym.name),
            timeline: sym.timeline.clone(),
            camera: None,
        };
        let return_scene_idx = self.scene_idx;
        let return_layer_idx = self.timeline_panel.active_layer_idx;
        let return_frame = self.current_frame;
        let scratch_idx = self.project.scenes.len();
        self.project.scenes.push(scratch_scene);
        let parent_history = std::mem::take(&mut self.history);
        self.symbol_edit_stack.push(SymbolEditEntry {
            symbol_id,
            symbol_name: sym.name,
            original_timeline: sym.timeline,
            parent_history,
            scratch_scene_id,
            return_scene_idx,
            return_layer_idx,
            return_frame,
            instance_transform,
        });
        self.scene_idx = scratch_idx;
        self.timeline_panel.active_layer_idx = 0;
        self.current_frame = 0;
        self.tools.clear_selection();
    }

    /// Syncs the active scratch symbol scene timeline back into `project.library.symbols`.
    pub fn sync_active_symbol_edit(&mut self) {
        if let Some(entry) = self.symbol_edit_stack.last()
            && let Some(scene) = self
                .project
                .scenes
                .iter()
                .find(|s| s.id == entry.scratch_scene_id)
        {
            let timeline = scene.timeline.clone();
            if let Some(sym) = self.project.library.symbols.get_mut(&entry.symbol_id) {
                sym.timeline = timeline;
            }
        }
    }

    /// Exits in-place symbol editing down to `target_depth` (`0` returns to the root scene).
    pub fn exit_symbol_edit_to_depth(&mut self, target_depth: usize) {
        while self.symbol_edit_stack.len() > target_depth {
            self.sync_active_symbol_edit();
            let Some(entry) = self.symbol_edit_stack.pop() else {
                break;
            };
            let new_timeline = self
                .project
                .scenes
                .iter()
                .position(|s| s.id == entry.scratch_scene_id)
                .map(|pos| self.project.scenes.remove(pos).timeline)
                .unwrap_or_else(|| entry.original_timeline.clone());
            self.scene_idx = entry.return_scene_idx.min(self.project.scenes.len().saturating_sub(1));
            self.timeline_panel.active_layer_idx = entry.return_layer_idx;
            self.current_frame = entry.return_frame;
            self.tools.clear_selection();
            self.history = entry.parent_history;
            if new_timeline != entry.original_timeline {
                let cmd = celari_model::UpdateSymbolTimelineCommand::new(
                    entry.symbol_id,
                    entry.original_timeline,
                    new_timeline,
                );
                let _ = self.history.execute(Box::new(cmd), &mut self.project);
            }
        }
        self.sync_recovery_snapshot();
    }

    /// Returns a clean clone of `self.project` with any temporary symbol-edit scratch scenes stripped.
    pub fn clean_project_for_serialization(&self) -> Project {
        if self.symbol_edit_stack.is_empty() {
            return self.project.clone();
        }
        let mut clean = self.project.clone();
        for entry in self.symbol_edit_stack.iter().rev() {
            if let Some(pos) = clean
                .scenes
                .iter()
                .position(|s| s.id == entry.scratch_scene_id)
            {
                let sc = clean.scenes.remove(pos);
                if let Some(sym) = clean.library.symbols.get_mut(&entry.symbol_id) {
                    sym.timeline = sc.timeline;
                }
            }
        }
        clean
    }

    /// Imports an SVG XML string onto the active keyframe as an undoable `VectorGroup`.
    pub fn import_svg_str(&mut self, svg_content: &str, name: &str) -> Result<usize, String> {
        let imported = celari_vector::import_svg(svg_content).map_err(|e| e.to_string())?;
        if imported.shapes.is_empty() {
            return Err(self
                .language
                .t("SVG contains no drawable shapes", "El SVG no contiene formas dibujables")
                .to_string());
        }
        let count = imported.shapes.len();
        let Some((sid, lid)) = self.active_scene_layer_ids() else {
            return Err("No active layer".to_string());
        };
        let stage_w = f64::from(self.project.settings.width);
        let stage_h = f64::from(self.project.settings.height);
        let scale = ((stage_w * 0.6) / imported.width.max(1.0))
            .min((stage_h * 0.6) / imported.height.max(1.0))
            .min(1.0);
        let gid = ElementId::new();
        let group = celari_model::VectorGroup {
            id: gid,
            shapes: imported.shapes,
            transform: celari_model::Transform2D {
                x: (stage_w - imported.width * scale) * 0.5,
                y: (stage_h - imported.height * scale) * 0.5,
                scale_x: scale,
                scale_y: scale,
                ..celari_model::Transform2D::IDENTITY
            },
            is_drawing_object: false,
        };
        let cmd = AddElementCommand::new(
            sid,
            lid,
            self.current_frame,
            DisplayElement::VectorObject(group),
        );
        self.history
            .execute(Box::new(cmd), &mut self.project)
            .map_err(|e| e.to_string())?;
        self.tools.select_only(gid);
        self.sync_active_symbol_edit();
        self.sync_recovery_snapshot();
        self.status_message = Some(format!(
            "{} {name} ({count} {})",
            self.language.t("Imported SVG", "SVG importado"),
            self.language.t("shapes", "formas")
        ));
        Ok(count)
    }

    pub fn import_svg_dialog(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("SVG", &["svg"])
            .pick_file()
        {
            match std::fs::read_to_string(&path) {
                Ok(content) => {
                    let name = path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("vector.svg");
                    if let Err(err) = self.import_svg_str(&content, name) {
                        self.status_message = Some(err);
                    }
                }
                Err(err) => {
                    self.status_message = Some(format!(
                        "{}: {err}",
                        self.language.t("Failed to read SVG", "Error al leer SVG")
                    ));
                }
            }
        }
    }

    pub fn load_from_path(&mut self, path: &Path) -> Result<(), String> {
        self.pause_playback();
        let (project, assets) = load_project(path).map_err(|e| e.to_string())?;
        self.has_active_project = true;
        self.project = project;
        self.assets = assets;
        self.history.clear();
        self.symbol_edit_stack.clear();
        self.project_path = Some(path.to_path_buf());
        self.scene_idx = 0;
        self.current_frame = 0;
        self.timeline_panel.active_layer_idx = 0;
        self.tools.clear_selection();
        self.stage
            .coords
            .set_stage_size(self.project.settings.width, self.project.settings.height);
        self.stage.has_fitted_initially = false;
        self.welcome_state.error = None;
        self.rebuild_runtime_caches();
        self.sync_audio_tracks();
        self.recent_projects.record_project(path, &self.project);
        self.sync_recovery_snapshot();
        self.status_message = Some(format!(
            "{} {}",
            self.language.t("Opened", "Abierto"),
            path.display()
        ));
        Ok(())
    }

    pub fn save_dialog_or_current(&mut self) {
        if let Some(path) = self.project_path.clone() {
            if let Err(err) = self.save_to_path(&path) {
                self.status_message = Some(format!(
                    "{}: {err}",
                    self.language.t("Failed to save", "Error al guardar")
                ));
            }
        } else {
            self.save_as_dialog();
        }
    }

    pub fn save_as_dialog(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .set_title(self.language.t("Save Celari Project", "Guardar proyecto Celari"))
            .add_filter(self.language.t("Celari Project", "Proyecto Celari"), &["clr"])
            .set_file_name(self.language.t("project.clr", "proyecto.clr"))
            .save_file()
        {
            let target = if path.extension().is_none() {
                path.with_extension("clr")
            } else {
                path
            };
            if let Err(err) = self.save_to_path(&target) {
                self.status_message = Some(format!(
                    "{}: {err}",
                    self.language.t("Failed to save", "Error al guardar")
                ));
            }
        }
    }

    pub fn open_project_dialog(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .set_title(self.language.t("Open Celari Project", "Abrir proyecto Celari"))
            .add_filter(self.language.t("Celari Project", "Proyecto Celari"), &["clr"])
            .pick_file()
            && let Err(err) = self.load_from_path(&path)
        {
            let message = format!(
                "{}: {err}",
                self.language.t("Failed to open", "Error al abrir")
            );
            if !self.has_active_project {
                self.welcome_state.error = Some(WelcomeError {
                    message: message.clone(),
                    failed_path: None,
                });
            }
            self.status_message = Some(message);
        }
    }

    /// Decodes an audio file (WAV/MP3/OGG/FLAC) via `celari-audio`, adds it to `Library`,
    /// creates/updates an `Audio` layer at `current_frame`, and loads tracks into `AudioEngine`.
    pub fn import_audio_bytes(
        &mut self,
        name: impl Into<String>,
        ext_hint: Option<&str>,
        raw_bytes: Vec<u8>,
    ) -> Result<AudioAssetId, String> {
        let name = name.into();
        let target_rate = self.project.settings.audio_sample_rate;
        let decoded = celari_audio::decode_bytes_to_rate(&raw_bytes, ext_hint, target_rate)
            .map_err(|e| e.to_string())?;
        let duration_secs = if target_rate > 0 {
            decoded.total_frames as f64 / f64::from(target_rate)
        } else {
            0.0
        };
        let total_samples = decoded.total_frames;
        let channels = decoded.channels;
        let source = build_audio_source(decoded).map_err(|e| e.to_string())?;
        let peaks = WaveformPeaks::from_source(source.as_ref());

        let asset_id = AudioAssetId::new();
        let ext = ext_hint.unwrap_or("bin");
        let meta = AudioAssetMeta {
            id: asset_id,
            name: name.clone(),
            archive_path: format!("assets/audio/{asset_id}.{ext}"),
            format: ext.to_string(),
            sample_rate: target_rate,
            channels,
            total_samples,
            duration_secs,
            folder_id: None,
        };

        self.project.library.audio_assets.insert(asset_id, meta);
        self.assets.audio.insert(asset_id, raw_bytes);
        self.audio_sources.insert(asset_id, source);
        self.waveforms.insert(asset_id, peaks);

        // Place onto a dedicated Audio layer starting at `current_frame`.
        if let Some(scene) = self.project.scenes.get(self.scene_idx) {
            let scene_id = scene.id;
            let frame_span = ((duration_secs * self.project.settings.fps.as_f64()).ceil() as u32)
                .max(1);
            let mut audio_layer = Layer::new_empty(name, LayerKind::Audio);
            let placement = AudioClipPlacement {
                id: celari_model::ClipId::new(),
                asset_id,
                sync_mode: AudioSyncMode::Stream,
                trim_start_samples: 0,
                trim_end_samples: None,
                volume_db: 0.0,
                pan: 0.0,
                fade_in_samples: 0,
                fade_out_samples: 0,
                loop_count: 0,
            };
            audio_layer.keyframes.insert(
                self.current_frame,
                Keyframe {
                    duration: frame_span,
                    content: KeyframeContent::Audio(celari_model::elements::AudioKeyframeContent {
                        clips: vec![placement],
                    }),
                    tween: None,
                    label: None,
                },
            );
            let cmd = AddLayerCommand::new(scene_id, audio_layer, Some(0));
            let _ = self.history.execute(Box::new(cmd), &mut self.project);
        }

        self.sync_audio_tracks();
        self.sync_recovery_snapshot();
        Ok(asset_id)
    }

    pub fn import_audio_dialog(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .set_title(self.language.t("Import audio track", "Importar pista de audio"))
            .add_filter("Audio", &["wav", "mp3", "ogg", "flac"])
            .pick_file()
        {
            let name = path
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| "audio".to_string());
            let ext = path
                .extension()
                .map(|s| s.to_string_lossy().to_lowercase());
            match std::fs::read(&path) {
                Ok(bytes) => match self.import_audio_bytes(name.clone(), ext.as_deref(), bytes) {
                    Ok(_) => {
                        self.status_message = Some(format!(
                            "{}: {name}",
                            self.language.t("Audio imported", "Audio importado")
                        ));
                    }
                    Err(err) => {
                        self.status_message = Some(format!(
                            "{}: {err}",
                            self.language.t("Failed to decode audio", "Error decodificando audio")
                        ));
                    }
                },
                Err(err) => {
                    self.status_message = Some(format!(
                        "{}: {err}",
                        self.language.t("Failed to read file", "Error leyendo archivo")
                    ));
                }
            }
        }
    }

    /// Decodes raw image bytes (PNG, JPEG, WebP, BMP, GIF, TIFF, PPM, etc.), embeds them in
    /// the project library and `AssetStore`, and caches the decoded `ImageData`.
    pub fn import_bitmap_bytes(
        &mut self,
        name: String,
        ext: Option<&str>,
        bytes: Vec<u8>,
    ) -> Result<BitmapAssetId, String> {
        let (w, h, img_data) = decode_image_bytes(&bytes)?;
        let fmt = ext
            .map(|e| e.trim().trim_start_matches('.').to_ascii_lowercase())
            .filter(|e| !e.is_empty())
            .unwrap_or_else(|| "png".to_string());
        let id = BitmapAssetId::new();
        let meta = BitmapAssetMeta {
            id,
            name,
            archive_path: format!("assets/images/{id}.{fmt}"),
            format: fmt,
            width: w,
            height: h,
            folder_id: None,
        };
        self.project.library.bitmap_assets.insert(id, meta);
        self.assets.images.insert(id, bytes);
        self.bitmaps.insert(id, img_data);
        self.sync_recovery_snapshot();
        Ok(id)
    }

    /// Places an imported library bitmap onto its own dedicated layer as either a scene
    /// Background (`LayerKind::Normal`, Z-index 0, exported) or a drawing Guide
    /// (`LayerKind::Guide`, semi-transparent, placed below the active drawing layer, excluded
    /// from exports and onion skin).
    pub fn place_bitmap_as_role(
        &mut self,
        asset_id: BitmapAssetId,
        role: ImagePlacementRole,
        fit: ImageFitMode,
    ) -> Result<celari_model::LayerId, String> {
        let meta = self
            .project
            .library
            .bitmap_assets
            .get(&asset_id)
            .cloned()
            .ok_or_else(|| {
                self.language
                    .t("Bitmap asset not found", "Imagen no encontrada en la biblioteca")
                    .to_string()
            })?;
        let scene = self
            .project
            .scenes
            .get(self.scene_idx)
            .ok_or_else(|| self.language.t("No active scene", "Sin escena activa").to_string())?;
        let scene_id = scene.id;
        let total_frames = scene.timeline.total_frames().max(1);
        let layer_count = scene.timeline.layers.len();

        let transform = compute_image_stage_transform(
            meta.width,
            meta.height,
            self.project.settings.width,
            self.project.settings.height,
            fit,
        );

        let stem = Path::new(&meta.name)
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(&meta.name);

        let (layer_name, layer_kind, opacity, insert_idx) = match role {
            ImagePlacementRole::Background => (
                format!("{}: {stem}", self.language.t("Background", "Fondo")),
                LayerKind::Normal,
                1.0,
                0,
            ),
            ImagePlacementRole::Guide => (
                format!("{}: {stem}", self.language.t("Guide", "Guía")),
                LayerKind::Guide,
                0.40,
                self.timeline_panel.active_layer_idx.min(layer_count),
            ),
        };

        let mut layer = Layer::new_empty(layer_name, layer_kind);
        layer.opacity = opacity;
        layer.locked = true;
        layer.visible = true;
        layer.keyframes.insert(
            0,
            Keyframe {
                duration: total_frames,
                content: KeyframeContent::Vector(vec![DisplayElement::BitmapInstance(
                    BitmapInstance {
                        id: celari_model::ElementId::new(),
                        asset_id,
                        transform,
                        color_effect: ColorEffect::default(),
                        blend_mode: BlendMode::Normal,
                    },
                )]),
                tween: None,
                label: None,
            },
        );
        let new_layer_id = layer.id;

        let cmd = AddLayerCommand::new(scene_id, layer, Some(insert_idx));
        self.history
            .execute(Box::new(cmd), &mut self.project)
            .map_err(|e| e.to_string())?;

        // Keep focus on the user's drawable layer so they can draw vectors immediately.
        if insert_idx <= self.timeline_panel.active_layer_idx {
            self.timeline_panel.active_layer_idx = self
                .timeline_panel
                .active_layer_idx
                .saturating_add(1)
                .min(self.project.scenes[self.scene_idx].timeline.layers.len().saturating_sub(1));
        }

        let layers = &self.project.scenes[self.scene_idx].timeline.layers;
        let current_ok = layers
            .get(self.timeline_panel.active_layer_idx)
            .is_some_and(|l| !l.locked && l.kind == LayerKind::Normal);
        if !current_ok
            && let Some(idx) = layers
                .iter()
                .rposition(|l| !l.locked && l.kind == LayerKind::Normal)
        {
            self.timeline_panel.active_layer_idx = idx;
        }

        self.tools.clear_selection();
        self.sync_recovery_snapshot();

        self.status_message = Some(match (role, self.language) {
            (ImagePlacementRole::Background, Language::English) => {
                format!("Background image '{stem}' added (locked at bottom layer)")
            }
            (ImagePlacementRole::Background, Language::Spanish) => {
                format!("Imagen de fondo '{stem}' añadida (bloqueada en capa inferior)")
            }
            (ImagePlacementRole::Guide, Language::English) => {
                format!("Guide image '{stem}' added at 40% opacity (excluded from exports)")
            }
            (ImagePlacementRole::Guide, Language::Spanish) => {
                format!("Imagen guía '{stem}' añadida al 40% de opacidad (no se exporta)")
            }
        });

        Ok(new_layer_id)
    }

    pub fn import_bitmap_dialog(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .set_title(self.language.t("Import image", "Importar imagen"))
            .add_filter(
                self.language.t("Images", "Imágenes"),
                SUPPORTED_IMAGE_EXTENSIONS,
            )
            .pick_file()
        {
            let name = path
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| "bitmap".to_string());
            let ext = path.extension().and_then(|s| s.to_str()).map(str::to_string);
            match std::fs::read(&path) {
                Ok(bytes) => match self.import_bitmap_bytes(name.clone(), ext.as_deref(), bytes) {
                    Ok(id) => {
                        if let Some(meta) = self.project.library.bitmap_assets.get(&id) {
                            self.status_message = Some(format!(
                                "{}: {name} ({}x{})",
                                self.language.t("Image imported", "Imagen importada"),
                                meta.width,
                                meta.height
                            ));
                        }
                    }
                    Err(err) => {
                        self.status_message = Some(format!(
                            "{}: {err}",
                            self.language
                                .t("Unsupported image format", "Formato de imagen no soportado")
                        ));
                    }
                },
                Err(err) => {
                    self.status_message = Some(format!(
                        "{}: {err}",
                        self.language.t("Failed to read image", "Error leyendo imagen")
                    ));
                }
            }
        }
    }

    pub fn import_bitmap_as_role_dialog(&mut self, role: ImagePlacementRole) {
        let title = match role {
            ImagePlacementRole::Background => self
                .language
                .t("Import background image", "Importar imagen de fondo"),
            ImagePlacementRole::Guide => self
                .language
                .t("Import guide image", "Importar imagen guía"),
        };
        if let Some(path) = rfd::FileDialog::new()
            .set_title(title)
            .add_filter(
                self.language.t("Images", "Imágenes"),
                SUPPORTED_IMAGE_EXTENSIONS,
            )
            .pick_file()
        {
            let name = path
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| "image".to_string());
            let ext = path.extension().and_then(|s| s.to_str()).map(str::to_string);
            match std::fs::read(&path) {
                Ok(bytes) => match self.import_bitmap_bytes(name, ext.as_deref(), bytes) {
                    Ok(id) => {
                        let fit = match role {
                            ImagePlacementRole::Background => ImageFitMode::Cover,
                            ImagePlacementRole::Guide => ImageFitMode::Contain,
                        };
                        if let Err(err) = self.place_bitmap_as_role(id, role, fit) {
                            self.status_message = Some(err);
                        }
                    }
                    Err(err) => {
                        self.status_message = Some(format!(
                            "{}: {err}",
                            self.language
                                .t("Unsupported image format", "Formato de imagen no soportado")
                        ));
                    }
                },
                Err(err) => {
                    self.status_message = Some(format!(
                        "{}: {err}",
                        self.language.t("Failed to read image", "Error leyendo imagen")
                    ));
                }
            }
        }
    }

    /// Rebuilds decoded audio sources, waveform caches, and bitmap textures after loading `.clr`.
    pub fn rebuild_runtime_caches(&mut self) {
        self.audio_sources.clear();
        self.waveforms.clear();
        self.bitmaps.clear();

        let target_rate = self.project.settings.audio_sample_rate;
        for (id, meta) in &self.project.library.audio_assets {
            if let Some(raw) = self.assets.audio.get(id)
                && let Ok(decoded) =
                    decode_bytes(raw, Some(meta.format.as_str())).or_else(|_| {
                        celari_audio::decode_bytes_to_rate(raw, Some(&meta.format), target_rate)
                    })
                && let Ok(source) = build_audio_source(decoded)
            {
                let peaks = WaveformPeaks::from_source(source.as_ref());
                self.audio_sources.insert(*id, source);
                self.waveforms.insert(*id, peaks);
            }
        }

        for (id, _meta) in &self.project.library.bitmap_assets {
            if let Some(raw) = self.assets.images.get(id)
                && let Ok((_, _, img_data)) = decode_image_bytes(raw)
            {
                self.bitmaps.insert(*id, img_data);
            }
        }
    }

    /// Pushes current scene audio placements into the lock-free `AudioEngine`.
    pub fn sync_audio_tracks(&mut self) {
        let Some(scene) = self.project.scenes.get(self.scene_idx) else {
            return;
        };
        let clips = collect_timeline_audio_clips(&scene.timeline);
        let mut pairs: Vec<(TimelineAudioClip, Arc<dyn AudioSource>)> = Vec::new();
        for clip in clips {
            if let Some(src) = self.audio_sources.get(&clip.placement.asset_id) {
                pairs.push((clip, Arc::clone(src)));
            }
        }
        let _ = self.audio_engine.set_clips(&pairs);
    }

    fn active_scene_layer_ids(&self) -> Option<(celari_model::SceneId, celari_model::LayerId)> {
        let scene = self.project.scenes.get(self.scene_idx)?;
        let layer = scene
            .timeline
            .layers
            .get(self.timeline_panel.active_layer_idx)?;
        Some((scene.id, layer.id))
    }

    fn sync_recovery_snapshot(&self) {
        if let Some(slot) = &self.recovery_slot
            && let Ok(mut guard) = slot.try_lock()
        {
            if self.has_active_project {
                *guard = Some((self.clean_project_for_serialization(), self.assets.clone()));
            } else {
                *guard = None;
            }
        }
    }

    /// Shows or hides the Timeline dock tab cleanly without disturbing the Stage.
    pub fn set_timeline_visible(&mut self, visible: bool) {
        self.show_timeline = visible;
        if visible {
            if self.dock_state.find_tab(&DockTab::Timeline).is_none() {
                if let Some(tab_path) = self.dock_state.find_tab(&DockTab::Stage)
                    && let Some(surface) = self.dock_state.get_surface_mut(tab_path.surface)
                    && let Some(tree) = surface.node_tree_mut()
                {
                    tree.split_below(tab_path.node, 0.72, vec![DockTab::Timeline]);
                    return;
                }
                let mut dock_state = DockState::new(vec![DockTab::Stage]);
                dock_state
                    .main_surface_mut()
                    .split_below(NodeIndex::root(), 0.72, vec![DockTab::Timeline]);
                self.dock_state = dock_state;
            }
        } else if let Some(loc) = self.dock_state.find_tab(&DockTab::Timeline) {
            self.dock_state.remove_tab(loc);
        }
    }

    /// Returns true if either Propiedades or Biblioteca is currently enabled.
    pub fn is_right_panel_visible(&self) -> bool {
        self.show_properties || self.show_library
    }

    /// Toggles the right inspector panel (Propiedades + Biblioteca) as a whole.
    pub fn toggle_right_panel(&mut self) {
        if self.is_right_panel_visible() {
            self.show_properties = false;
            self.show_library = false;
        } else {
            self.show_properties = true;
            self.show_library = true;
        }
    }

    /// Restores all panels and the default Stage + Timeline layout.
    pub fn reset_panel_layout(&mut self) {
        self.focus_mode = false;
        self.show_toolbar = true;
        self.show_properties = true;
        self.show_library = true;
        self.show_timeline = true;
        let mut dock_state = DockState::new(vec![DockTab::Stage]);
        dock_state
            .main_surface_mut()
            .split_below(NodeIndex::root(), 0.72, vec![DockTab::Timeline]);
        self.dock_state = dock_state;
    }

    fn show_top_bar(&mut self, ui: &mut Ui, tokens: &ThemeTokens) {
        let ctx = ui.ctx().clone();
        let lang = self.language;
        let is_maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));

        egui::Panel::top("celari_top_bar")
            .exact_size(38.0)
            .frame(
                egui::Frame::NONE
                    .fill(tokens.bg_panel)
                    .stroke(Stroke::new(1.0, tokens.divider_color()))
                    .inner_margin(egui::Margin::symmetric(8, 4)),
            )
            .show(ui, |ui| {
                egui::MenuBar::new().ui(ui, |ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;

                    // 1. Celari brand mark (clicks back to Welcome screen when a project is open)
                    let (brand_rect, brand_resp) =
                        ui.allocate_exact_size(vec2(24.0, 24.0), Sense::click());
                    if self.has_active_project && brand_resp.hovered() {
                        ui.painter().rect_filled(
                            brand_rect,
                            CornerRadius::same(5),
                            tokens.bg_hover,
                        );
                        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                    }
                    paint_celari_brand_mark(
                        &ui.painter_at(brand_rect),
                        brand_rect.center(),
                        18.0,
                        tokens,
                    );
                    if self.has_active_project {
                        if brand_resp
                            .on_hover_text(lang.t(
                                "Welcome / Recent Projects",
                                "Inicio / Proyectos recientes",
                            ))
                            .clicked()
                        {
                            self.request_project_transition(PendingProjectTransition::GoWelcome);
                        }
                    } else {
                        brand_resp.on_hover_text("Celari Studio");
                    }

                    ui.add_space(4.0);

                    // 2. Classic menu bar items (File, Edit, View, Settings)
                    self.show_menu_bar_items(ui, &ctx, tokens);

                    if self.has_active_project {
                        ui.add_space(4.0);
                        paint_subtle_divider(ui, tokens);
                        ui.add_space(4.0);

                        // 3. Sleek Undo / Redo icon buttons (Antigravity-style)
                        let undo_clicked = titlebar_icon_button(
                            ui,
                            tokens,
                            vec2(26.0, 26.0),
                            self.history.can_undo(),
                            false,
                            lang.t("Undo (Ctrl+Z)", "Deshacer (Ctrl+Z)"),
                            |painter, center, color| paint_undo_icon(painter, center, color),
                        );
                        if undo_clicked {
                            self.handle_shortcut(ShortcutAction::Undo);
                        }

                        let redo_clicked = titlebar_icon_button(
                            ui,
                            tokens,
                            vec2(26.0, 26.0),
                            self.history.can_redo(),
                            false,
                            lang.t("Redo (Ctrl+Y)", "Rehacer (Ctrl+Y)"),
                            |painter, center, color| paint_redo_icon(painter, center, color),
                        );
                        if redo_clicked {
                            self.handle_shortcut(ShortcutAction::Redo);
                        }

                        ui.add_space(4.0);
                        paint_subtle_divider(ui, tokens);
                        ui.add_space(4.0);

                        // 3b. Compact Scene Edit Bar (Flash-style quick scene switcher)
                        if let Some(scene_act) = self.scene_panel.show_compact_selector(
                            ui,
                            tokens,
                            lang,
                            &self.project,
                            self.scene_idx,
                        ) {
                            self.handle_scene_action(scene_act);
                        }
                    }

                    // 4. Right side controls + center draggable titlebar area
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;

                        // Window controls: Close, Maximize/Restore, Minimize
                        if window_control_button(
                            ui,
                            tokens,
                            true,
                            lang.t("Close", "Cerrar"),
                            paint_window_close_icon,
                        ) {
                            self.request_quit(&ctx);
                        }

                        if window_control_button(
                            ui,
                            tokens,
                            false,
                            if is_maximized {
                                lang.t("Restore", "Restaurar")
                            } else {
                                lang.t("Maximize", "Maximizar")
                            },
                            if is_maximized {
                                paint_window_restore_icon
                            } else {
                                paint_window_maximize_icon
                            },
                        ) {
                            ctx.send_viewport_cmd(ViewportCommand::Maximized(!is_maximized));
                        }

                        if window_control_button(
                            ui,
                            tokens,
                            false,
                            lang.t("Minimize", "Minimizar"),
                            paint_window_minimize_icon,
                        ) {
                            ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
                        }

                        ui.add_space(4.0);
                        paint_subtle_divider(ui, tokens);
                        ui.add_space(4.0);

                        // Settings gear/sliders icon
                        if titlebar_icon_button(
                            ui,
                            tokens,
                            vec2(26.0, 26.0),
                            true,
                            self.settings_open,
                            lang.t("Settings", "Configuración"),
                            |painter, center, color| paint_settings_icon(painter, center, color),
                        ) {
                            self.settings_open = !self.settings_open;
                        }

                        // Panel visibility toggles (only shown when a project is open)
                        if self.has_active_project {
                            let right_active = !self.focus_mode && self.is_right_panel_visible();
                            if titlebar_panel_toggle_button(
                                ui,
                                tokens,
                                right_active,
                                lang.t(
                                    "Show/hide right panel (Properties & Library)",
                                    "Mostrar/ocultar panel derecho (Propiedades y Biblioteca)",
                                ),
                                |painter, center, color| {
                                    paint_panel_right_icon(painter, center, color, right_active);
                                },
                            ) {
                                if self.focus_mode {
                                    self.focus_mode = false;
                                    self.show_properties = true;
                                    self.show_library = true;
                                } else {
                                    self.toggle_right_panel();
                                }
                            }

                            let bottom_active = self.show_timeline;
                            if titlebar_panel_toggle_button(
                                ui,
                                tokens,
                                bottom_active,
                                lang.t("Show/hide Timeline", "Mostrar/ocultar Línea de tiempo"),
                                |painter, center, color| {
                                    paint_panel_bottom_icon(painter, center, color, bottom_active);
                                },
                            ) {
                                self.set_timeline_visible(!self.show_timeline);
                            }

                            let left_active = !self.focus_mode && self.show_toolbar;
                            if titlebar_panel_toggle_button(
                                ui,
                                tokens,
                                left_active,
                                lang.t("Show/hide toolbar", "Mostrar/ocultar barra de herramientas"),
                                |painter, center, color| {
                                    paint_panel_left_icon(painter, center, color, left_active);
                                },
                            ) {
                                if self.focus_mode {
                                    self.focus_mode = false;
                                    self.show_toolbar = true;
                                } else {
                                    self.show_toolbar = !self.show_toolbar;
                                }
                            }
                        }

                        // 5. Center draggable title & status area (fills remaining space)
                        let drag_width = ui.available_width().max(24.0);
                        let (drag_rect, drag_resp) =
                            ui.allocate_exact_size(vec2(drag_width, 28.0), Sense::click_and_drag());

                        if drag_resp.double_clicked() {
                            ctx.send_viewport_cmd(ViewportCommand::Maximized(!is_maximized));
                        } else if drag_resp.drag_started_by(egui::PointerButton::Primary) {
                            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
                        }

                        if drag_width >= 90.0 {
                            let title_text = if self.has_active_project {
                                let scene_name = self
                                    .project
                                    .scenes
                                    .get(self.scene_idx)
                                    .map(|s| s.name.as_str())
                                    .unwrap_or_else(|| lang.t("Scene", "Escena"));
                                if let Some(msg) = &self.status_message {
                                    format!(
                                        "{} · {scene_name}  —  {msg}",
                                        self.project.metadata.title
                                    )
                                } else {
                                    format!("{} · {scene_name}", self.project.metadata.title)
                                }
                            } else if let Some(msg) = &self.status_message {
                                format!("Celari Studio  —  {msg}")
                            } else {
                                "Celari Studio".to_string()
                            };
                            let painter = ui.painter_at(drag_rect);
                            let font = egui::FontId::proportional(12.0);
                            let galley = painter.layout_no_wrap(
                                title_text,
                                font,
                                tokens.text_secondary,
                            );
                            let text_pos = pos2(
                                drag_rect.center().x - galley.size().x * 0.5,
                                drag_rect.center().y - galley.size().y * 0.5,
                            );
                            if self.has_active_project && self.history.is_dirty() {
                                painter.circle_filled(
                                    pos2(text_pos.x - 8.0, drag_rect.center().y),
                                    3.0,
                                    tokens.accent,
                                );
                            }
                            painter.galley(text_pos, galley, tokens.text_secondary);
                        }
                    });
                });
            });
    }

    fn show_menu_bar_items(&mut self, ui: &mut Ui, ctx: &egui::Context, tokens: &ThemeTokens) {
        let lang = self.language;
        ui.spacing_mut().button_padding = vec2(7.0, 3.0);

        // --- FILE / ARCHIVO ---
            let active = self.has_active_project;
            ui.menu_button(
                RichText::new(lang.t("File", "Archivo"))
                    .size(12.5)
                    .color(tokens.text_primary),
                |ui| {
                    ui.set_min_width(220.0);
                    if menu_row_button(ui, lang.t("New Project...", "Nuevo proyecto..."), "Ctrl+N") {
                        self.request_project_transition(
                            PendingProjectTransition::OpenNewProjectDialog,
                        );
                        ui.close();
                    }
                    if menu_row_button(ui, lang.t("Open Project...", "Abrir proyecto..."), "Ctrl+O") {
                        self.request_project_transition(
                            PendingProjectTransition::OpenProjectDialog,
                        );
                        ui.close();
                    }
                    if ui
                        .add_enabled(
                            active,
                            egui::Button::new(lang.t(
                                "Welcome / Recent Projects",
                                "Inicio / Proyectos recientes",
                            )),
                        )
                        .clicked()
                    {
                        self.request_project_transition(PendingProjectTransition::GoWelcome);
                        ui.close();
                    }
                    ui.separator();
                    ui.add_enabled_ui(active, |ui| {
                        if menu_row_button(ui, lang.t("Save", "Guardar"), "Ctrl+S") {
                            self.save_dialog_or_current();
                            ui.close();
                        }
                        if menu_row_button(ui, lang.t("Save As...", "Guardar como..."), "") {
                            self.save_as_dialog();
                            ui.close();
                        }
                        ui.separator();
                        if menu_row_button(
                            ui,
                            lang.t("Document Properties...", "Propiedades del documento..."),
                            "Ctrl+J",
                        ) {
                            self.document_dialog
                                .open_for_project(&self.project, self.stage.clip_to_stage);
                            ui.close();
                        }
                        ui.separator();
                        if menu_row_button(
                            ui,
                            lang.t("Open External Library...", "Abrir biblioteca externa..."),
                            "",
                        ) {
                            self.open_external_library_dialog();
                            ui.close();
                        }
                        if menu_row_button(
                            ui,
                            lang.t("Save Library as Master...", "Guardar biblioteca como maestra..."),
                            "",
                        ) {
                            self.save_library_master_dialog();
                            ui.close();
                        }
                        ui.separator();
                        if menu_row_button(ui, lang.t("Import Audio...", "Importar audio..."), "") {
                            self.import_audio_dialog();
                            ui.close();
                        }
                        if menu_row_button(ui, lang.t("Import SVG...", "Importar SVG..."), "") {
                            self.import_svg_dialog();
                            ui.close();
                        }
                        if menu_row_button(ui, lang.t("Import Image...", "Importar imagen..."), "") {
                            self.import_bitmap_dialog();
                            ui.close();
                        }
                        if menu_row_button(
                            ui,
                            lang.t("Import Background Image...", "Importar imagen de fondo..."),
                            "",
                        ) {
                            self.import_bitmap_as_role_dialog(ImagePlacementRole::Background);
                            ui.close();
                        }
                        if menu_row_button(
                            ui,
                            lang.t("Import Guide Image...", "Importar imagen guía..."),
                            "",
                        ) {
                            self.import_bitmap_as_role_dialog(ImagePlacementRole::Guide);
                            ui.close();
                        }
                        ui.separator();
                        if menu_row_button(ui, lang.t("Export...", "Exportar..."), "") {
                            self.export_dialog.open_for_project_at_frame(
                                &self.project,
                                self.scene_idx,
                                self.current_frame,
                            );
                            ui.close();
                        }
                    });
                    ui.separator();
                    if menu_row_button(ui, lang.t("Quit", "Salir"), "Alt+F4") {
                        self.request_quit(&ctx);
                        ui.close();
                    }
                },
            );

            // --- EDIT / EDITAR ---
            ui.menu_button(
                RichText::new(lang.t("Edit", "Editar"))
                    .size(12.5)
                    .color(if active {
                        tokens.text_primary
                    } else {
                        tokens.text_muted
                    }),
                |ui| {
                    ui.set_min_width(220.0);
                    ui.add_enabled_ui(active, |ui| {
                    if ui
                        .add_enabled(
                            self.history.can_undo(),
                            egui::Button::new(lang.t("Undo", "Deshacer")).shortcut_text("Ctrl+Z"),
                        )
                        .clicked()
                    {
                        self.handle_shortcut(ShortcutAction::Undo);
                        ui.close();
                    }
                    if ui
                        .add_enabled(
                            self.history.can_redo(),
                            egui::Button::new(lang.t("Redo", "Rehacer")).shortcut_text("Ctrl+Y"),
                        )
                        .clicked()
                    {
                        self.handle_shortcut(ShortcutAction::Redo);
                        ui.close();
                    }
                    ui.separator();
                    let has_sel = !self.tools.selected_ids.is_empty();
                    let has_clip = self.clipboard.has_content();
                    if ui
                        .add_enabled(
                            has_sel,
                            egui::Button::new(lang.t("Copy", "Copiar")).shortcut_text("Ctrl+C"),
                        )
                        .clicked()
                    {
                        self.handle_shortcut(ShortcutAction::CopySelection);
                        ui.close();
                    }
                    if ui
                        .add_enabled(
                            has_sel,
                            egui::Button::new(lang.t("Cut", "Cortar")).shortcut_text("Ctrl+X"),
                        )
                        .clicked()
                    {
                        self.handle_shortcut(ShortcutAction::CutSelection);
                        ui.close();
                    }
                    if ui
                        .add_enabled(
                            has_clip,
                            egui::Button::new(lang.t("Paste", "Pegar")).shortcut_text("Ctrl+V"),
                        )
                        .clicked()
                    {
                        self.handle_shortcut(ShortcutAction::Paste);
                        ui.close();
                    }
                    if ui
                        .add_enabled(
                            has_clip,
                            egui::Button::new(lang.t("Paste in Place", "Pegar in situ"))
                                .shortcut_text("Ctrl+Shift+V"),
                        )
                        .clicked()
                    {
                        self.handle_shortcut(ShortcutAction::PasteInPlace);
                        ui.close();
                    }
                    ui.separator();
                    if ui
                        .add_enabled(
                            has_sel,
                            egui::Button::new(lang.t("Delete Selection", "Eliminar selección"))
                                .shortcut_text(lang.t("Del", "Supr")),
                        )
                        .clicked()
                    {
                        self.handle_shortcut(ShortcutAction::DeleteSelection);
                        ui.close();
                    }
                    if ui
                        .add_enabled(
                            has_sel,
                            egui::Button::new(lang.t("Duplicate Selection", "Duplicar selección"))
                                .shortcut_text("Ctrl+D"),
                        )
                        .clicked()
                    {
                        self.handle_shortcut(ShortcutAction::DuplicateSelection);
                        ui.close();
                    }
                    if ui
                        .add_enabled(
                            self.tools.selected_ids.len() >= 2,
                            egui::Button::new(lang.t("Group", "Agrupar")).shortcut_text("Ctrl+G"),
                        )
                        .clicked()
                    {
                        self.handle_shortcut(ShortcutAction::GroupSelection);
                        ui.close();
                    }
                    if ui
                        .add_enabled(
                            has_sel,
                            egui::Button::new(lang.t("Ungroup", "Desagrupar"))
                                .shortcut_text("Ctrl+Shift+G"),
                        )
                        .clicked()
                    {
                        self.handle_shortcut(ShortcutAction::UngroupSelection);
                        ui.close();
                    }
                    if ui
                        .add_enabled(
                            has_sel,
                            egui::Button::new(lang.t("Convert to Symbol...", "Convertir en Símbolo..."))
                                .shortcut_text("F8"),
                        )
                        .clicked()
                    {
                        self.handle_shortcut(ShortcutAction::ConvertToSymbol);
                        ui.close();
                    }
                    if ui
                        .add_enabled(
                            has_sel,
                            egui::Button::new(lang.t("Break Apart Symbol", "Romper símbolo"))
                                .shortcut_text("Ctrl+B"),
                        )
                        .clicked()
                    {
                        self.handle_shortcut(ShortcutAction::BreakApartSymbol);
                        ui.close();
                    }
                    let (can_join, can_fwd, can_bwd) = self
                        .project
                        .scenes
                        .get(self.scene_idx)
                        .and_then(|s| {
                            s.timeline
                                .layers
                                .get(self.timeline_panel.active_layer_idx)
                        })
                        .filter(|l| !l.locked)
                        .and_then(|l| l.keyframe_at(self.current_frame))
                        .and_then(|(_, kf)| kf.content.as_vector())
                        .map(|els| {
                            let join = can_join_selection(
                                els,
                                &self.tools.selected_ids,
                                DEFAULT_JOIN_TOLERANCE_WORLD,
                            );
                            let (fwd, bwd) =
                                selection_arrange_bounds(els, &self.tools.selected_ids);
                            (join, fwd, bwd)
                        })
                        .unwrap_or((false, false, false));
                    if ui
                        .add_enabled(
                            can_join,
                            egui::Button::new(lang.t("Join Paths", "Unir trazos"))
                                .shortcut_text("Ctrl+Shift+J"),
                        )
                        .clicked()
                    {
                        self.handle_shortcut(ShortcutAction::JoinPaths);
                        ui.close();
                    }
                    ui.add_enabled_ui(has_sel, |ui| {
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
                                self.handle_shortcut(ShortcutAction::BringToFront);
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
                                self.handle_shortcut(ShortcutAction::BringForward);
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
                                self.handle_shortcut(ShortcutAction::SendBackward);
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
                                self.handle_shortcut(ShortcutAction::SendToBack);
                                ui.close();
                            }
                            ui.separator();
                            if ui
                                .button(lang.t("Flip Horizontal", "Voltear horizontalmente"))
                                .clicked()
                            {
                                apply_flip_selection(
                                    &mut self.project,
                                    &mut self.history,
                                    self.scene_idx,
                                    self.timeline_panel.active_layer_idx,
                                    self.current_frame,
                                    &self.tools.selected_ids,
                                    FlipAxis::Horizontal,
                                );
                                ui.close();
                            }
                            if ui
                                .button(lang.t("Flip Vertical", "Voltear verticalmente"))
                                .clicked()
                            {
                                apply_flip_selection(
                                    &mut self.project,
                                    &mut self.history,
                                    self.scene_idx,
                                    self.timeline_panel.active_layer_idx,
                                    self.current_frame,
                                    &self.tools.selected_ids,
                                    FlipAxis::Vertical,
                                );
                                ui.close();
                            }
                        });
                        ui.menu_button(lang.t("Modify Path", "Modificar trazo"), |ui| {
                            if ui.button(lang.t("Smooth", "Suavizar")).clicked() {
                                self.handle_stage_context_action(
                                    StageContextAction::SmoothSelection,
                                );
                                ui.close();
                            }
                            if ui.button(lang.t("Straighten", "Enderezar")).clicked() {
                                self.handle_stage_context_action(
                                    StageContextAction::StraightenSelection,
                                );
                                ui.close();
                            }
                            if ui.button(lang.t("Optimize Curves", "Optimizar curvas")).clicked() {
                                self.handle_stage_context_action(
                                    StageContextAction::OptimizeSelection,
                                );
                                ui.close();
                            }
                            if ui
                                .button(lang.t(
                                    "Convert Lines to Fills",
                                    "Convertir líneas en relleno",
                                ))
                                .clicked()
                            {
                                self.handle_stage_context_action(
                                    StageContextAction::ConvertLinesToFills,
                                );
                                ui.close();
                            }
                            ui.separator();
                            if ui
                                .button(lang.t("Expand Fill (+4 px)", "Expandir relleno (+4 px)"))
                                .clicked()
                            {
                                self.handle_stage_context_action(StageContextAction::ExpandFill(
                                    4.0,
                                ));
                                ui.close();
                            }
                            if ui
                                .button(lang.t("Inset Fill (-4 px)", "Contraer relleno (-4 px)"))
                                .clicked()
                            {
                                self.handle_stage_context_action(StageContextAction::ExpandFill(
                                    -4.0,
                                ));
                                ui.close();
                            }
                        });
                        if self.tools.selected_ids.len() >= 2 {
                            ui.menu_button(lang.t("Combine Objects", "Combinar objetos"), |ui| {
                                for (op, en, es) in [
                                    (BooleanOp::Union, "Union", "Unión"),
                                    (BooleanOp::Difference, "Punch (Subtract)", "Perforar (Restar)"),
                                    (BooleanOp::Intersection, "Intersect", "Intersección"),
                                    (BooleanOp::Xor, "Xor (Crop Overlap)", "Xor (Excluir cruce)"),
                                ] {
                                    if ui.button(lang.t(en, es)).clicked() {
                                        self.handle_stage_context_action(
                                            StageContextAction::CombineBoolean(op),
                                        );
                                        ui.close();
                                    }
                                }
                            });
                        }
                    });
                    ui.separator();
                    if menu_row_button(ui, lang.t("Insert Frame", "Insertar fotograma"), "F5") {
                        self.handle_shortcut(ShortcutAction::InsertFrame);
                        ui.close();
                    }
                    if menu_row_button(ui, lang.t("Remove Frame", "Quitar fotograma"), "Shift+F5") {
                        self.handle_shortcut(ShortcutAction::RemoveFrame);
                        ui.close();
                    }
                    if menu_row_button(ui, lang.t("Insert Keyframe", "Insertar fotograma clave"), "F6") {
                        self.handle_shortcut(ShortcutAction::InsertKeyframe);
                        ui.close();
                    }
                    if menu_row_button(
                        ui,
                        lang.t("Insert Blank Keyframe", "Insertar fotograma clave vacío"),
                        "F7",
                    ) {
                        self.handle_shortcut(ShortcutAction::InsertBlankKeyframe);
                        ui.close();
                    }
                    });
                },
            );

            // --- VIEW / VER ---
            ui.menu_button(
                RichText::new(lang.t("View", "Ver")).size(12.5).color(if active {
                    tokens.text_primary
                } else {
                    tokens.text_muted
                }),
                |ui| {
                    ui.set_min_width(230.0);
                    ui.add_enabled_ui(active, |ui| {
                    ui.label(
                        RichText::new(lang.t("Panels & Tools", "Paneles y herramientas"))
                            .size(11.0)
                            .color(tokens.text_muted),
                    );
                    if ui
                        .checkbox(&mut self.show_toolbar, lang.t("Toolbar", "Barra de herramientas"))
                        .clicked()
                    {
                        if self.show_toolbar {
                            self.focus_mode = false;
                        }
                    }
                    let mut timeline_vis = self.show_timeline;
                    if ui.checkbox(&mut timeline_vis, lang.t("Timeline", "Línea de tiempo")).clicked() {
                        self.set_timeline_visible(timeline_vis);
                    }
                    if ui
                        .checkbox(&mut self.show_properties, lang.t("Properties", "Propiedades"))
                        .clicked()
                    {
                        if self.show_properties {
                            self.focus_mode = false;
                        }
                    }
                    if ui
                        .checkbox(&mut self.show_library, lang.t("Library", "Biblioteca"))
                        .clicked()
                    {
                        if self.show_library {
                            self.focus_mode = false;
                        }
                    }
                    if ui.button(lang.t("Reset Layout", "Restablecer diseño")).clicked() {
                        self.reset_panel_layout();
                        ui.close();
                    }

                    ui.separator();
                    ui.checkbox(&mut self.focus_mode, lang.t("Focus Mode (Tab)", "Modo Enfoque (Tab)"));
                    ui.checkbox(&mut self.onion_skin.enabled, lang.t("Onion Skin (Alt+O)", "Papel Cebolla (Alt+O)"));
                    ui.checkbox(
                        &mut self.stage.show_guides,
                        lang.t("Show Guide Layers", "Mostrar capas guía"),
                    );
                    ui.checkbox(
                        &mut self.stage.clip_to_stage,
                        lang.t("Clip Outside Stage", "Recortar fuera del escenario"),
                    );
                    ui.checkbox(&mut self.scene_panel.open, lang.t("Scenes (Shift+F2)", "Escenas (Shift+F2)"));
                    ui.menu_button(lang.t("Go to Scene", "Ir a escena"), |ui| {
                        let count = self.project.scenes.len();
                        if ui
                            .add_enabled(
                                self.scene_idx > 0,
                                egui::Button::new(lang.t("Previous Scene", "Escena anterior")),
                            )
                            .clicked()
                        {
                            self.handle_scene_action(ScenePanelAction::SelectScene(
                                self.scene_idx - 1,
                            ));
                            ui.close();
                        }
                        if ui
                            .add_enabled(
                                self.scene_idx + 1 < count,
                                egui::Button::new(lang.t("Next Scene", "Escena siguiente")),
                            )
                            .clicked()
                        {
                            self.handle_scene_action(ScenePanelAction::SelectScene(
                                self.scene_idx + 1,
                            ));
                            ui.close();
                        }
                        ui.separator();
                        let names: Vec<String> =
                            self.project.scenes.iter().map(|s| s.name.clone()).collect();
                        for (idx, name) in names.into_iter().enumerate() {
                            if ui
                                .selectable_label(idx == self.scene_idx, format!("{}. {name}", idx + 1))
                                .clicked()
                            {
                                self.handle_scene_action(ScenePanelAction::SelectScene(idx));
                                ui.close();
                            }
                        }
                    });

                    ui.separator();
                    if menu_row_button(ui, lang.t("Zoom In", "Acercar"), "+") {
                        self.stage.coords.set_zoom(self.stage.coords.zoom * 1.25);
                        ui.close();
                    }
                    if menu_row_button(ui, lang.t("Zoom Out", "Alejar"), "-") {
                        self.stage.coords.set_zoom(self.stage.coords.zoom / 1.25);
                        ui.close();
                    }
                    if menu_row_button(ui, lang.t("Zoom to 100%", "Zoom al 100%"), "") {
                        self.stage.coords.reset_100();
                        ui.close();
                    }
                    if menu_row_button(ui, lang.t("Fit Stage", "Ajustar escenario"), "") {
                        self.stage.coords.fit_stage(28.0);
                        ui.close();
                    }
                    ui.separator();
                    ui.menu_button(lang.t("Canvas View", "Vista del lienzo"), |ui| {
                        if ui
                            .button(lang.t("Rotate View Left (-15°)", "Rotar vista izq. (-15°)"))
                            .clicked()
                        {
                            self.stage.coords.rotate_by(-15.0_f64.to_radians());
                            ui.close();
                        }
                        if ui
                            .button(lang.t("Rotate View Right (+15°)", "Rotar vista der. (+15°)"))
                            .clicked()
                        {
                            self.stage.coords.rotate_by(15.0_f64.to_radians());
                            ui.close();
                        }
                        if ui
                            .button(lang.t("Reset View Rotation", "Restablecer rotación"))
                            .clicked()
                        {
                            self.stage.coords.reset_rotation();
                            ui.close();
                        }
                        ui.checkbox(
                            &mut self.stage.coords.flip_x,
                            lang.t("Flip View Horizontally", "Voltear vista horizontal"),
                        );
                        if ui
                            .button(lang.t("Reset View", "Restablecer vista"))
                            .clicked()
                        {
                            self.stage.coords.reset_view();
                            ui.close();
                        }
                    });
                    ui.menu_button(lang.t("Grid, Guides & Snap", "Rejilla, guías y ajuste"), |ui| {
                        ui.checkbox(
                            &mut self.tools.snap.show_grid,
                            lang.t("Show Grid (Ctrl+Alt+G)", "Mostrar rejilla (Ctrl+Alt+G)"),
                        );
                        ui.checkbox(
                            &mut self.tools.snap.snap_to_grid,
                            lang.t("Snap to Grid", "Ajustar a rejilla"),
                        );
                        ui.horizontal(|ui| {
                            ui.label(lang.t("Grid size:", "Tamaño:"));
                            for sz in [16.0_f64, 32.0, 64.0] {
                                ui.selectable_value(
                                    &mut self.tools.snap.grid_size,
                                    sz,
                                    format!("{sz:.0}px"),
                                );
                            }
                        });
                        ui.separator();
                        ui.checkbox(
                            &mut self.tools.snap.show_rulers,
                            lang.t("Show Rulers (Ctrl+R)", "Mostrar reglas (Ctrl+R)"),
                        );
                        ui.checkbox(
                            &mut self.tools.snap.show_guides,
                            lang.t("Show Guides", "Mostrar guías"),
                        );
                        ui.checkbox(
                            &mut self.tools.snap.snap_to_guides,
                            lang.t("Snap to Guides", "Ajustar a guías"),
                        );
                        ui.checkbox(
                            &mut self.tools.snap.snap_to_objects,
                            lang.t("Snap to Objects", "Ajustar a objetos"),
                        );
                        ui.checkbox(
                            &mut self.tools.snap.snap_to_stage,
                            lang.t("Snap to Stage Edges", "Ajustar a bordes del escenario"),
                        );
                        if !self.tools.snap.guides_x.is_empty()
                            || !self.tools.snap.guides_y.is_empty()
                        {
                            ui.separator();
                            if ui
                                .button(lang.t("Clear Guides", "Borrar guías"))
                                .clicked()
                            {
                                self.tools.snap.clear_guides();
                                ui.close();
                            }
                        }
                    });
                    });
                },
            );

            // --- SETTINGS / CONFIGURACIÓN ---
            ui.menu_button(
                RichText::new(lang.t("Settings", "Configuración"))
                    .size(12.5)
                    .color(tokens.text_primary),
                |ui| {
                    ui.set_min_width(220.0);
                    ui.label(
                        RichText::new(lang.t("Interface Theme", "Tema de interfaz"))
                            .size(11.0)
                            .color(tokens.text_muted),
                    );
                    let mut theme = self.theme_mode;
                    if ui
                        .radio_value(
                            &mut theme,
                            ThemeMode::GrafitoSuave,
                            lang.t("Soft Graphite (Dark)", "Grafito Suave (Oscuro)"),
                        )
                        .clicked()
                    {
                        self.set_theme_mode(theme);
                        ui.close();
                    }
                    if ui
                        .radio_value(
                            &mut theme,
                            ThemeMode::ModoClaroNeutro,
                            lang.t("Neutral Light (Light)", "Modo Claro Neutro (Claro)"),
                        )
                        .clicked()
                    {
                        self.set_theme_mode(theme);
                        ui.close();
                    }
                    ui.separator();
                    ui.label(
                        RichText::new(lang.t("Language", "Idioma"))
                            .size(11.0)
                            .color(tokens.text_muted),
                    );
                    for option in Language::ALL {
                        let mut selected = self.language;
                        if ui
                            .radio_value(&mut selected, option, option.native_name())
                            .clicked()
                        {
                            self.set_language(option);
                            ui.close();
                        }
                    }
                    ui.separator();
                    if menu_row_button(ui, lang.t("Preferences...", "Preferencias..."), "") {
                        self.settings_open = true;
                        ui.close();
                    }
                },
            );
    }

    fn show_settings_dialog(&mut self, ctx: &egui::Context, tokens: &ThemeTokens) {
        if !self.settings_open {
            return;
        }
        let lang = self.language;
        let mut open = self.settings_open;
        let mut changed = false;
        let mut reset_defaults = false;
        let mut reset_layout = false;

        const WIN_CONTENT_W: f32 = 660.0;
        const SIDEBAR_INNER_W: f32 = 148.0;
        const GAP_W: f32 = 10.0;
        const RIGHT_W: f32 = WIN_CONTENT_W - (SIDEBAR_INNER_W + 12.0) - GAP_W;
        const BODY_H: f32 = 388.0;

        egui::Window::new(lang.t("Preferences", "Preferencias"))
            .id(egui::Id::NULL.with("celari_settings_window"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .auto_sized()
            .anchor(egui::Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .show(ctx, |ui| {
                ui.set_width(WIN_CONTENT_W);
                let divider = tokens.divider_color();
                ui.horizontal_top(|ui| {
                    // Left category sidebar (160 px outer, 148 px inner)
                    egui::Frame::NONE
                        .fill(tokens.bg_elevated)
                        .corner_radius(CornerRadius::same(6))
                        .stroke(Stroke::new(1.0, divider))
                        .inner_margin(egui::Margin::same(6))
                        .show(ui, |ui| {
                            ui.vertical(|ui| {
                                ui.set_width(SIDEBAR_INNER_W);
                                ui.set_min_height(BODY_H - 12.0);
                                let tabs = [
                                    (SettingsTab::General, lang.t("General", "General")),
                                    (
                                        SettingsTab::Drawing,
                                        lang.t("Drawing & Tablet", "Dibujo y Tableta"),
                                    ),
                                    (SettingsTab::Stage, lang.t("Stage", "Escenario")),
                                    (SettingsTab::Animation, lang.t("Animation", "Animación")),
                                    (
                                        SettingsTab::Performance,
                                        lang.t("Performance", "Rendimiento"),
                                    ),
                                    (SettingsTab::Shortcuts, lang.t("Shortcuts", "Atajos")),
                                ];
                                for (tab, label) in tabs {
                                    let selected = self.settings_tab == tab;
                                    let btn = egui::Button::new(
                                        RichText::new(label)
                                            .size(12.0)
                                            .strong()
                                            .color(if selected {
                                                tokens.accent
                                            } else {
                                                tokens.text_primary
                                            }),
                                    )
                                    .selected(selected)
                                    .min_size(vec2(SIDEBAR_INNER_W, 28.0));
                                    if ui
                                        .with_layout(
                                            egui::Layout::top_down_justified(egui::Align::LEFT),
                                            |ui| ui.add(btn),
                                        )
                                        .inner
                                        .clicked()
                                    {
                                        self.settings_tab = tab;
                                    }
                                    ui.add_space(2.0);
                                }
                            });
                        });

                    ui.add_space(GAP_W);

                    // Right scrollable pane
                    ui.vertical(|ui| {
                        ui.set_width(RIGHT_W);
                        ui.set_max_width(RIGHT_W);
                        ui.set_min_height(BODY_H);
                        egui::ScrollArea::vertical()
                            .id_salt(("celari_settings_scroll", self.settings_tab as u8))
                            .max_height(BODY_H)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.set_width(RIGHT_W - 14.0);
                                match self.settings_tab {
                                    SettingsTab::General => {
                                        settings_heading(ui, tokens, lang.t("Appearance", "Apariencia"));
                                        ui.horizontal(|ui| {
                                            ui.label(lang.t("Theme:", "Tema:"));
                                            changed |= ui
                                                .radio_value(
                                                    &mut self.prefs.theme_mode,
                                                    ThemeMode::GrafitoSuave,
                                                    lang.t("Soft Graphite", "Grafito Suave"),
                                                )
                                                .changed();
                                            changed |= ui
                                                .radio_value(
                                                    &mut self.prefs.theme_mode,
                                                    ThemeMode::ModoClaroNeutro,
                                                    lang.t("Neutral Light", "Modo Claro Neutro"),
                                                )
                                                .changed();
                                        });
                                        ui.horizontal(|ui| {
                                            ui.label(lang.t("Language:", "Idioma:"));
                                            for option in Language::ALL {
                                                changed |= ui
                                                    .radio_value(
                                                        &mut self.prefs.language,
                                                        option,
                                                        option.native_name(),
                                                    )
                                                    .changed();
                                            }
                                        });
                                        let mut scale_pct = self.prefs.ui_scale * 100.0;
                                        if ui
                                            .add(
                                                egui::Slider::new(&mut scale_pct, 90.0..=130.0)
                                                    .step_by(5.0)
                                                    .suffix("%")
                                                    .text(lang.t("UI Scale", "Escala de interfaz")),
                                            )
                                            .changed()
                                        {
                                            self.prefs.ui_scale = scale_pct / 100.0;
                                            changed = true;
                                        }

                                        ui.add_space(8.0);
                                        ui.separator();
                                        settings_heading(ui, tokens, lang.t("Workspace Panels", "Paneles"));
                                        changed |= ui
                                            .checkbox(
                                                &mut self.prefs.remember_panels,
                                                lang.t("Remember panel visibility", "Recordar paneles visibles"),
                                            )
                                            .changed();
                                        ui.horizontal_wrapped(|ui| {
                                            if ui
                                                .checkbox(&mut self.show_toolbar, lang.t("Toolbar", "Herramientas"))
                                                .changed()
                                            {
                                                changed = true;
                                            }
                                            let mut tl_vis = self.show_timeline;
                                            if ui
                                                .checkbox(&mut tl_vis, lang.t("Timeline", "Línea de tiempo"))
                                                .changed()
                                            {
                                                self.set_timeline_visible(tl_vis);
                                                changed = true;
                                            }
                                            if ui
                                                .checkbox(&mut self.show_properties, lang.t("Properties", "Propiedades"))
                                                .changed()
                                            {
                                                changed = true;
                                            }
                                            if ui
                                                .checkbox(&mut self.show_library, lang.t("Library", "Biblioteca"))
                                                .changed()
                                            {
                                                changed = true;
                                            }
                                        });
                                        if ui.small_button(lang.t("Reset Layout", "Restablecer diseño")).clicked() {
                                            reset_layout = true;
                                        }

                                        ui.add_space(8.0);
                                        ui.separator();
                                        settings_heading(ui, tokens, lang.t("History & Recovery", "Historial y Recuperación"));
                                        ui.horizontal(|ui| {
                                            ui.label(lang.t("Undo limit:", "Límite de deshacer:"));
                                            changed |= ui
                                                .add(
                                                    egui::DragValue::new(&mut self.prefs.undo_limit)
                                                        .range(50..=1000)
                                                        .speed(10),
                                                )
                                                .changed();
                                        });
                                        ui.horizontal(|ui| {
                                            ui.label(lang.t("Autosave interval (0 = off):", "Autoguardado (0 = off):"));
                                            changed |= ui
                                                .add(
                                                    egui::DragValue::new(&mut self.prefs.autosave_interval_secs)
                                                        .range(0..=600)
                                                        .speed(10)
                                                        .suffix(" s"),
                                                )
                                                .changed();
                                        });
                                        ui.horizontal(|ui| {
                                            ui.label(lang.t("Projects folder:", "Carpeta de proyectos:"));
                                            let mut dir_str = self
                                                .prefs
                                                .default_projects_dir
                                                .as_ref()
                                                .map(|p| p.display().to_string())
                                                .unwrap_or_default();
                                            if ui
                                                .add(
                                                    egui::TextEdit::singleline(&mut dir_str)
                                                        .desired_width(180.0),
                                                )
                                                .changed()
                                            {
                                                self.prefs.default_projects_dir = if dir_str.trim().is_empty() {
                                                    None
                                                } else {
                                                    Some(PathBuf::from(dir_str.trim()))
                                                };
                                                changed = true;
                                            }
                                            if ui.small_button(lang.t("Browse...", "Examinar...")).clicked()
                                                && let Some(folder) = rfd::FileDialog::new().pick_folder()
                                            {
                                                self.prefs.default_projects_dir = Some(folder);
                                                changed = true;
                                            }
                                            if self.prefs.default_projects_dir.is_some()
                                                && ui.small_button("×").clicked()
                                            {
                                                self.prefs.default_projects_dir = None;
                                                changed = true;
                                            }
                                        });
                                    }
                                    SettingsTab::Drawing => {
                                        settings_heading(ui, tokens, lang.t("Drawing Mode", "Modo de dibujo"));
                                        ui.horizontal_wrapped(|ui| {
                                            if ui
                                                .radio_value(
                                                    &mut self.prefs.default_object_drawing,
                                                    false,
                                                    lang.t("Merge Drawing (DCEL)", "Dibujo Combinado (DCEL)"),
                                                )
                                                .changed()
                                            {
                                                self.tools.settings.object_drawing = false;
                                                changed = true;
                                            }
                                            if ui
                                                .radio_value(
                                                    &mut self.prefs.default_object_drawing,
                                                    true,
                                                    lang.t("Object Drawing (J)", "Dibujo de Objetos (J)"),
                                                )
                                                .changed()
                                            {
                                                self.tools.settings.object_drawing = true;
                                                changed = true;
                                            }
                                        });

                                        ui.add_space(8.0);
                                        ui.separator();
                                        settings_heading(ui, tokens, lang.t("Tablet & Stylus", "Tableta y Lápiz Óptico"));
                                        ui.horizontal(|ui| {
                                            ui.label(lang.t("Pressure curve:", "Curva de presión:"));
                                            for (curve, lbl) in [
                                                (PressureCurve::Soft, lang.t("Soft", "Suave")),
                                                (PressureCurve::Linear, lang.t("Linear", "Lineal")),
                                                (PressureCurve::Firm, lang.t("Firm", "Firme")),
                                            ] {
                                                if ui
                                                    .radio_value(&mut self.prefs.tablet_curve, curve, lbl)
                                                    .changed()
                                                {
                                                    self.tools.settings.tablet_settings.pressure_curve = curve;
                                                    changed = true;
                                                }
                                            }
                                        });
                                        // Mini pressure curve visualization
                                        let (graph_rect, _) = ui.allocate_exact_size(vec2(180.0, 56.0), Sense::hover());
                                        let gp = ui.painter_at(graph_rect);
                                        gp.rect_filled(graph_rect, CornerRadius::same(4), tokens.bg_canvas);
                                        gp.rect_stroke(
                                            graph_rect,
                                            CornerRadius::same(4),
                                            Stroke::new(1.0, divider),
                                            egui::epaint::StrokeKind::Inside,
                                        );
                                        let mut pts = Vec::with_capacity(25);
                                        for i in 0..=24 {
                                            let x = i as f64 / 24.0;
                                            let y = self.prefs.tablet_curve.apply(x);
                                            let px = graph_rect.left() + 8.0 + (graph_rect.width() - 16.0) * x as f32;
                                            let py = graph_rect.bottom() - 6.0 - (graph_rect.height() - 12.0) * y as f32;
                                            pts.push(egui::pos2(px, py));
                                        }
                                        gp.add(egui::Shape::line(pts, Stroke::new(2.0, tokens.accent)));

                                        if ui
                                            .add(
                                                egui::Slider::new(&mut self.prefs.tablet_min_pressure, 0.0..=0.9)
                                                    .text(lang.t("Min pressure", "Presión mínima")),
                                            )
                                            .changed()
                                        {
                                            if self.prefs.tablet_max_pressure < self.prefs.tablet_min_pressure + 0.05 {
                                                self.prefs.tablet_max_pressure = (self.prefs.tablet_min_pressure + 0.05).min(1.0);
                                            }
                                            self.tools.settings.tablet_settings.min_pressure = self.prefs.tablet_min_pressure;
                                            self.tools.settings.tablet_settings.max_pressure = self.prefs.tablet_max_pressure;
                                            changed = true;
                                        }
                                        if ui
                                            .add(
                                                egui::Slider::new(&mut self.prefs.tablet_max_pressure, 0.1..=1.0)
                                                    .text(lang.t("Max pressure", "Presión máxima")),
                                            )
                                            .changed()
                                        {
                                            if self.prefs.tablet_min_pressure > self.prefs.tablet_max_pressure - 0.05 {
                                                self.prefs.tablet_min_pressure = (self.prefs.tablet_max_pressure - 0.05).max(0.0);
                                            }
                                            self.tools.settings.tablet_settings.min_pressure = self.prefs.tablet_min_pressure;
                                            self.tools.settings.tablet_settings.max_pressure = self.prefs.tablet_max_pressure;
                                            changed = true;
                                        }
                                        if ui
                                            .checkbox(
                                                &mut self.prefs.tablet_use_tilt,
                                                lang.t("Use stylus tilt for nib angle", "Usar inclinación para ángulo del plumín"),
                                            )
                                            .changed()
                                        {
                                            self.tools.settings.tablet_settings.use_tilt = self.prefs.tablet_use_tilt;
                                            changed = true;
                                        }
                                        if ui
                                            .checkbox(
                                                &mut self.prefs.tablet_auto_eraser_tip,
                                                lang.t("Auto-switch to Eraser with rear tip", "Auto-borrador con punta trasera"),
                                            )
                                            .changed()
                                        {
                                            self.tools.settings.tablet_settings.auto_eraser_tip = self.prefs.tablet_auto_eraser_tip;
                                            changed = true;
                                        }

                                        ui.add_space(8.0);
                                        ui.separator();
                                        settings_heading(ui, tokens, lang.t("Pencil & Brush Defaults", "Lápiz y Pincel por defecto"));
                                        if ui
                                            .add(
                                                egui::Slider::new(&mut self.prefs.default_pencil_smoothing, 0.0..=0.95)
                                                    .text(lang.t("Pencil smoothing", "Suavizado lápiz")),
                                            )
                                            .changed()
                                        {
                                            self.tools.settings.pencil_config.smoothing = self.prefs.default_pencil_smoothing;
                                            changed = true;
                                        }
                                        if ui
                                            .checkbox(
                                                &mut self.prefs.default_pencil_auto_close,
                                                lang.t("Auto-close pencil loops", "Auto-cerrar trazos de lápiz"),
                                            )
                                            .changed()
                                        {
                                            self.tools.settings.auto_close_pencil = self.prefs.default_pencil_auto_close;
                                            changed = true;
                                        }
                                        if ui
                                            .add(
                                                egui::Slider::new(&mut self.prefs.default_pencil_close_dist, 4.0..=64.0)
                                                    .suffix(" px")
                                                    .text(lang.t("Auto-close distance", "Distancia de cierre")),
                                            )
                                            .changed()
                                        {
                                            self.tools.settings.pencil_close_distance = self.prefs.default_pencil_close_dist;
                                            changed = true;
                                        }
                                        if ui
                                            .add(
                                                egui::Slider::new(&mut self.prefs.default_brush_smoothing, 0.0..=0.95)
                                                    .text(lang.t("Brush smoothing", "Suavizado pincel")),
                                            )
                                            .changed()
                                        {
                                            self.tools.settings.brush_config.smoothing = self.prefs.default_brush_smoothing;
                                            changed = true;
                                        }
                                    }
                                    SettingsTab::Stage => {
                                        settings_heading(ui, tokens, lang.t("Grid & Guides", "Rejilla y Guías"));
                                        ui.horizontal(|ui| {
                                            ui.label(lang.t("Default grid size:", "Tamaño rejilla:"));
                                            for sz in [16.0_f64, 32.0, 64.0] {
                                                if ui
                                                    .selectable_value(&mut self.prefs.default_grid_size, sz, format!("{sz:.0}px"))
                                                    .clicked()
                                                {
                                                    self.tools.snap.grid_size = sz;
                                                    changed = true;
                                                }
                                            }
                                            if ui
                                                .add(
                                                    egui::DragValue::new(&mut self.prefs.default_grid_size)
                                                        .range(4.0..=256.0)
                                                        .suffix(" px"),
                                                )
                                                .changed()
                                            {
                                                self.tools.snap.grid_size = self.prefs.default_grid_size;
                                                changed = true;
                                            }
                                        });
                                        changed |= ui
                                            .checkbox(
                                                &mut self.prefs.show_grid_on_start,
                                                lang.t("Show grid on start", "Mostrar rejilla al iniciar"),
                                            )
                                            .changed();
                                        changed |= ui
                                            .checkbox(
                                                &mut self.prefs.show_rulers_on_start,
                                                lang.t("Show rulers on start", "Mostrar reglas al iniciar"),
                                            )
                                            .changed();
                                        changed |= ui
                                            .checkbox(
                                                &mut self.prefs.clip_to_stage_on_start,
                                                lang.t("Clip to stage bounds on start", "Recortar al escenario al iniciar"),
                                            )
                                            .changed();

                                        ui.add_space(8.0);
                                        ui.separator();
                                        settings_heading(ui, tokens, lang.t("Snapping", "Ajuste (Snap)"));
                                        changed |= ui
                                            .checkbox(&mut self.prefs.snap_to_grid_on_start, lang.t("Snap to grid", "Ajustar a rejilla"))
                                            .changed();
                                        changed |= ui
                                            .checkbox(&mut self.prefs.snap_to_guides_on_start, lang.t("Snap to guides", "Ajustar a guías"))
                                            .changed();
                                        changed |= ui
                                            .checkbox(&mut self.prefs.snap_to_objects_on_start, lang.t("Snap to objects", "Ajustar a objetos"))
                                            .changed();
                                        changed |= ui
                                            .checkbox(&mut self.prefs.snap_to_stage_on_start, lang.t("Snap to stage edges", "Ajustar al escenario"))
                                            .changed();
                                        changed |= ui
                                            .add(
                                                egui::Slider::new(&mut self.prefs.snap_tolerance_px, 2.0..=24.0)
                                                    .suffix(" px")
                                                    .text(lang.t("Snap tolerance", "Tolerancia de ajuste")),
                                            )
                                            .changed();

                                        ui.add_space(8.0);
                                        ui.separator();
                                        settings_heading(ui, tokens, lang.t("Navigation", "Navegación"));
                                        changed |= ui
                                            .checkbox(
                                                &mut self.prefs.invert_zoom_wheel,
                                                lang.t("Invert mouse wheel zoom direction", "Invertir dirección de zoom con la rueda"),
                                            )
                                            .changed();
                                    }
                                    SettingsTab::Animation => {
                                        settings_heading(ui, tokens, lang.t("New Project Defaults", "Valores por defecto (Nuevo proyecto)"));
                                        ui.horizontal(|ui| {
                                            ui.label(lang.t("Resolution:", "Resolución:"));
                                            changed |= ui
                                                .add(
                                                    egui::DragValue::new(&mut self.prefs.default_new_width)
                                                        .range(16..=8192)
                                                        .prefix("W "),
                                                )
                                                .changed();
                                            changed |= ui
                                                .add(
                                                    egui::DragValue::new(&mut self.prefs.default_new_height)
                                                        .range(16..=8192)
                                                        .prefix("H "),
                                                )
                                                .changed();
                                        });
                                        ui.horizontal(|ui| {
                                            ui.label("FPS:");
                                            for (num, den, lbl) in [(12, 1, "12"), (24, 1, "24"), (30, 1, "30"), (60, 1, "60")] {
                                                let active = self.prefs.default_new_fps_num == num
                                                    && self.prefs.default_new_fps_den == den;
                                                if ui.selectable_label(active, lbl).clicked() {
                                                    self.prefs.default_new_fps_num = num;
                                                    self.prefs.default_new_fps_den = den;
                                                    changed = true;
                                                }
                                            }
                                            changed |= ui
                                                .add(egui::DragValue::new(&mut self.prefs.default_new_fps_num).range(1..=240))
                                                .changed();
                                            ui.label("/");
                                            changed |= ui
                                                .add(egui::DragValue::new(&mut self.prefs.default_new_fps_den).range(1..=1001))
                                                .changed();
                                        });

                                        ui.add_space(8.0);
                                        ui.separator();
                                        settings_heading(ui, tokens, lang.t("Onion Skin", "Papel Cebolla"));
                                        if ui
                                            .add(
                                                egui::Slider::new(&mut self.prefs.onion_prev_frames, 0..=10)
                                                    .text(lang.t("Previous frames", "Fotogramas anteriores")),
                                            )
                                            .changed()
                                        {
                                            self.onion_skin.prev_frames = self.prefs.onion_prev_frames;
                                            changed = true;
                                        }
                                        if ui
                                            .add(
                                                egui::Slider::new(&mut self.prefs.onion_next_frames, 0..=10)
                                                    .text(lang.t("Next frames", "Fotogramas siguientes")),
                                            )
                                            .changed()
                                        {
                                            self.onion_skin.next_frames = self.prefs.onion_next_frames;
                                            changed = true;
                                        }
                                        if ui
                                            .add(
                                                egui::Slider::new(&mut self.prefs.onion_base_opacity, 0.05..=1.0)
                                                    .text(lang.t("Base opacity", "Opacidad base")),
                                            )
                                            .changed()
                                        {
                                            self.onion_skin.base_opacity = self.prefs.onion_base_opacity;
                                            changed = true;
                                        }
                                        if ui
                                            .checkbox(
                                                &mut self.prefs.onion_outlines_only,
                                                lang.t("Outlines only", "Solo contornos"),
                                            )
                                            .changed()
                                        {
                                            self.onion_skin.outlines_only = self.prefs.onion_outlines_only;
                                            changed = true;
                                        }
                                        ui.horizontal(|ui| {
                                            ui.label(lang.t("Previous tint:", "Color anterior:"));
                                            if ui.color_edit_button_srgb(&mut self.prefs.onion_prev_rgb).changed() {
                                                self.onion_skin.prev_tint = ColorRgba8::new(
                                                    self.prefs.onion_prev_rgb[0],
                                                    self.prefs.onion_prev_rgb[1],
                                                    self.prefs.onion_prev_rgb[2],
                                                    0x42,
                                                );
                                                changed = true;
                                            }
                                            ui.add_space(12.0);
                                            ui.label(lang.t("Next tint:", "Color siguiente:"));
                                            if ui.color_edit_button_srgb(&mut self.prefs.onion_next_rgb).changed() {
                                                self.onion_skin.next_tint = ColorRgba8::new(
                                                    self.prefs.onion_next_rgb[0],
                                                    self.prefs.onion_next_rgb[1],
                                                    self.prefs.onion_next_rgb[2],
                                                    0x3D,
                                                );
                                                changed = true;
                                            }
                                        });
                                    }
                                    SettingsTab::Performance => {
                                        settings_heading(ui, tokens, lang.t("Render Engine", "Motor Gráfico"));
                                        ui.horizontal(|ui| {
                                            changed |= ui
                                                .radio_value(&mut self.prefs.prefer_gpu, true, "GPU (wgpu)")
                                                .changed();
                                            changed |= ui
                                                .radio_value(&mut self.prefs.prefer_gpu, false, "CPU (vello_cpu)")
                                                .changed();
                                        });
                                        let active_gpu = self.stage.is_gpu_active();
                                        ui.label(
                                            RichText::new(match lang {
                                                Language::English => format!(
                                                    "Active engine: {}",
                                                    if active_gpu { "GPU (wgpu)" } else { "CPU (vello_cpu)" }
                                                ),
                                                Language::Spanish => format!(
                                                    "Motor activo: {}",
                                                    if active_gpu { "GPU (wgpu)" } else { "CPU (vello_cpu)" }
                                                ),
                                            })
                                            .size(11.5)
                                            .color(tokens.text_secondary),
                                        );
                                        if self.prefs.prefer_gpu != active_gpu {
                                            ui.label(
                                                RichText::new(lang.t(
                                                    "Restart Celari to apply render engine change.",
                                                    "Reinicia Celari para aplicar el cambio de motor gráfico.",
                                                ))
                                                .size(11.0)
                                                .color(tokens.accent),
                                            );
                                        }

                                        ui.add_space(8.0);
                                        ui.separator();
                                        settings_heading(ui, tokens, lang.t("Export & FFmpeg", "Exportación y FFmpeg"));
                                        ui.horizontal(|ui| {
                                            ui.label("ffmpeg:");
                                            let mut path_str = self
                                                .prefs
                                                .ffmpeg_path
                                                .as_ref()
                                                .map(|p| p.display().to_string())
                                                .unwrap_or_default();
                                            if ui
                                                .add(
                                                    egui::TextEdit::singleline(&mut path_str)
                                                        .hint_text(lang.t("System PATH (default)", "PATH del sistema (por defecto)"))
                                                        .desired_width(185.0),
                                                )
                                                .changed()
                                            {
                                                self.prefs.ffmpeg_path = if path_str.trim().is_empty() {
                                                    None
                                                } else {
                                                    Some(PathBuf::from(path_str.trim()))
                                                };
                                                self.ffmpeg_check_status = None;
                                                changed = true;
                                            }
                                            if ui.small_button(lang.t("Browse...", "Examinar...")).clicked()
                                                && let Some(file) = rfd::FileDialog::new().pick_file()
                                            {
                                                self.prefs.ffmpeg_path = Some(file);
                                                self.ffmpeg_check_status = None;
                                                changed = true;
                                            }
                                            if ui.small_button(lang.t("Check", "Comprobar")).clicked() {
                                                let bin = self
                                                    .prefs
                                                    .ffmpeg_path
                                                    .clone()
                                                    .unwrap_or_else(|| PathBuf::from("ffmpeg"));
                                                self.ffmpeg_check_status = Some(
                                                    match std::process::Command::new(&bin).arg("-version").output() {
                                                        Ok(out) if out.status.success() => {
                                                            let first_line = String::from_utf8_lossy(&out.stdout)
                                                                .lines()
                                                                .next()
                                                                .unwrap_or("ffmpeg OK")
                                                                .to_string();
                                                            Ok(first_line)
                                                        }
                                                        Ok(out) => Err(format!("Exit status: {}", out.status)),
                                                        Err(err) => Err(err.to_string()),
                                                    },
                                                );
                                            }
                                        });
                                        if let Some(status) = &self.ffmpeg_check_status {
                                            match status {
                                                Ok(line) => {
                                                    ui.add(
                                                        egui::Label::new(
                                                            RichText::new(format!("OK: {line}"))
                                                                .size(11.0)
                                                                .color(tokens.onion_next),
                                                        )
                                                        .wrap(),
                                                    );
                                                }
                                                Err(err) => {
                                                    ui.add(
                                                        egui::Label::new(
                                                            RichText::new(format!(
                                                                "{}: {err}",
                                                                lang.t("Unavailable", "No disponible")
                                                            ))
                                                            .size(11.0)
                                                            .color(tokens.onion_prev),
                                                        )
                                                        .wrap(),
                                                    );
                                                }
                                            }
                                        }
                                        ui.add_space(4.0);
                                        ui.horizontal(|ui| {
                                            ui.label(lang.t("Default format:", "Formato por defecto:"));
                                            for (code, lbl) in [
                                                ("mp4", "MP4 (H.264)"),
                                                ("webm", "WebM (VP9)"),
                                                ("png-seq", lang.t("PNG Seq + WAV", "Sec. PNG + WAV")),
                                            ] {
                                                let active = self.prefs.default_export_format == code;
                                                if ui.selectable_label(active, lbl).clicked() {
                                                    self.prefs.default_export_format = code.to_string();
                                                    self.export_dialog.apply_preference_defaults(
                                                        &self.prefs.default_export_format,
                                                        self.prefs.default_export_transparent_png,
                                                        self.prefs.ffmpeg_path.clone(),
                                                        self.prefs.prefer_gpu,
                                                    );
                                                    changed = true;
                                                }
                                            }
                                        });
                                        if ui
                                            .checkbox(
                                                &mut self.prefs.default_export_transparent_png,
                                                lang.t("Transparent PNG background by default", "Fondo transparente en PNG por defecto"),
                                            )
                                            .changed()
                                        {
                                            self.export_dialog.transparent_background = self.prefs.default_export_transparent_png;
                                            changed = true;
                                        }
                                    }
                                    SettingsTab::Shortcuts => {
                                        settings_heading(ui, tokens, lang.t("Keyboard Shortcuts", "Atajos de teclado"));
                                        ui.horizontal(|ui| {
                                            ui.add(
                                                egui::TextEdit::singleline(&mut self.shortcuts_search)
                                                    .hint_text(lang.t("Search action or key...", "Buscar acción o tecla..."))
                                                    .desired_width((RIGHT_W - 48.0).max(160.0)),
                                            );
                                            if !self.shortcuts_search.is_empty()
                                                && ui.small_button("×").clicked()
                                            {
                                                self.shortcuts_search.clear();
                                            }
                                        });
                                        ui.add_space(6.0);
                                        let filtered = filter_shortcuts(&self.shortcuts_search, lang);
                                        if filtered.is_empty() {
                                            ui.label(
                                                RichText::new(lang.t("No matching shortcuts.", "No hay atajos coincidentes."))
                                                    .color(tokens.text_muted),
                                            );
                                        } else {
                                            for cat in ShortcutCategory::ALL {
                                                let group: Vec<_> = filtered
                                                    .iter()
                                                    .copied()
                                                    .filter(|e| e.category == cat)
                                                    .collect();
                                                if group.is_empty() {
                                                    continue;
                                                }
                                                ui.label(
                                                    RichText::new(cat.label_for(lang))
                                                        .strong()
                                                        .size(11.5)
                                                        .color(tokens.accent),
                                                );
                                                egui::Grid::new(("shortcuts_grid", cat as u8))
                                                    .num_columns(2)
                                                    .min_col_width(240.0)
                                                    .spacing([12.0, 3.0])
                                                    .striped(true)
                                                    .show(ui, |ui| {
                                                        for entry in group {
                                                            ui.label(
                                                                RichText::new(entry.action_for(lang))
                                                                    .size(11.5)
                                                                    .color(tokens.text_primary),
                                                            );
                                                            ui.label(
                                                                RichText::new(entry.keys)
                                                                    .monospace()
                                                                    .size(11.0)
                                                                    .color(tokens.text_secondary),
                                                            );
                                                            ui.end_row();
                                                        }
                                                    });
                                                ui.add_space(6.0);
                                            }
                                        }
                                    }
                                }
                            });
                    });
                });

                ui.add_space(6.0);
                ui.separator();
                ui.horizontal(|ui| {
                    if ui
                        .button(lang.t("Reset Defaults", "Restablecer valores por defecto"))
                        .clicked()
                    {
                        reset_defaults = true;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button(lang.t("Close", "Cerrar")).clicked() {
                            self.settings_open = false;
                        }
                    });
                });
            });

        if reset_defaults {
            let defaults = AppPreferences::default();
            self.apply_preferences(defaults);
            self.save_current_preferences();
        } else if changed {
            self.save_current_preferences();
        }
        if reset_layout {
            self.reset_panel_layout();
            self.save_current_preferences();
        }
        self.settings_open &= open;
    }

    fn show_left_toolbar(&mut self, ui: &mut Ui, tokens: &ThemeTokens) {
        egui::Panel::left("celari_left_toolbar")
            .exact_size(78.0)
            .resizable(false)
            .frame(
                egui::Frame::NONE
                    .fill(tokens.bg_panel)
                    .stroke(Stroke::new(1.0, tokens.divider_color()))
                    .inner_margin(egui::Margin::symmetric(6, 6)),
            )
            .show(ui, |ui| {
                ui.vertical(|ui| {
                    for chunk in ToolKind::SELECTION_GROUP.chunks(2) {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            for &tool in chunk {
                                self.tool_icon_button(ui, tokens, tool);
                            }
                        });
                        ui.add_space(3.0);
                    }
                    ui.add_space(2.0);
                    ui.separator();
                    ui.add_space(4.0);
                    for chunk in ToolKind::CREATION_GROUP.chunks(2) {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            for &tool in chunk {
                                self.tool_icon_button(ui, tokens, tool);
                            }
                        });
                        ui.add_space(3.0);
                    }
                    ui.add_space(2.0);
                    ui.separator();
                    ui.add_space(4.0);
                    let obj_on = self.tools.settings.object_drawing;
                    let mode_btn = egui::Button::new(
                        RichText::new(if obj_on { "Obj (J)" } else { "Mrg (J)" })
                            .size(10.0)
                            .strong()
                            .color(if obj_on {
                                tokens.accent
                            } else {
                                tokens.text_secondary
                            }),
                    )
                    .fill(if obj_on {
                        Color32::from_rgba_unmultiplied(
                            tokens.accent.r(),
                            tokens.accent.g(),
                            tokens.accent.b(),
                            32,
                        )
                    } else {
                        Color32::TRANSPARENT
                    })
                    .stroke(Stroke::new(
                        1.0,
                        if obj_on {
                            tokens.accent
                        } else {
                            tokens.divider_color()
                        },
                    ))
                    .min_size(vec2(64.0, 24.0));
                    if ui
                        .add(mode_btn)
                        .on_hover_text(self.language.t(
                            "Toggle Merge Drawing / Object Drawing (J)",
                            "Alternar Dibujo Combinado / Dibujo de Objetos (J)",
                        ))
                        .clicked()
                    {
                        self.handle_shortcut(ShortcutAction::ToggleObjectDrawing);
                    }
                });
            });
    }

    fn tool_icon_button(&mut self, ui: &mut Ui, tokens: &ThemeTokens, tool: ToolKind) {
        let active = self.tools.active_tool == tool;
        let size = vec2(30.0, 27.0);
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());

        let bg = if active {
            Color32::from_rgba_unmultiplied(tokens.accent.r(), tokens.accent.g(), tokens.accent.b(), 36)
        } else if response.hovered() {
            tokens.bg_hover
        } else {
            Color32::TRANSPARENT
        };
        let fg = if active {
            tokens.accent
        } else {
            tokens.text_primary
        };

        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, CornerRadius::same(6), bg);
        if active {
            painter.rect_stroke(
                rect,
                CornerRadius::same(6),
                Stroke::new(1.0, tokens.accent),
                egui::epaint::StrokeKind::Inside,
            );
        }

        paint_tool_vector_icon(&painter, rect.center(), tool, fg);

        if response.on_hover_text(tool.tooltip_for(self.language)).clicked() {
            self.handle_shortcut(ShortcutAction::SelectTool(tool));
        }
    }

    /// Renders one complete frame of the Celari Studio UI into `ui`.
    pub fn show_ui(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        if self.theme_applied != Some(self.theme_mode) {
            self.theme_mode.tokens().apply(&ctx);
            self.theme_applied = Some(self.theme_mode);
        }
        let target_zoom = self.prefs.ui_scale.clamp(0.9, 1.3);
        if (self.applied_ui_scale - target_zoom).abs() > 1e-3 {
            ctx.set_zoom_factor(target_zoom);
            self.applied_ui_scale = target_zoom;
        }
        if self.persist_preferences
            && self.has_active_project
            && self.prefs.autosave_interval_secs > 0
            && self.history.is_dirty()
            && self.last_autosave.elapsed() >= Duration::from_secs(self.prefs.autosave_interval_secs)
        {
            let dir = std::env::temp_dir().join("celari_recovery");
            let clean = self.clean_project_for_serialization();
            let _ = celari_model::write_recovery_snapshot(
                &dir,
                &clean.metadata.title,
                &clean,
                &self.assets,
            );
            self.last_autosave = Instant::now();
        }

        // Intercept OS/window-manager close requests (Alt+F4, X button) if there are unsaved changes.
        if ctx.input(|i| i.viewport().close_requested())
            && !self.allow_close
            && self.has_unsaved_changes()
        {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.pending_transition = Some(PendingProjectTransition::QuitApp);
        }

        let tokens = self.theme_mode.tokens();
        let (actions, space_pan_held) = collect_frame_shortcuts(&ctx);
        if self.pending_transition.is_none() {
            for action in actions {
                if !self.has_active_project
                    && !matches!(
                        action,
                        ShortcutAction::NewProject | ShortcutAction::OpenProject
                    )
                {
                    continue;
                }
                self.handle_shortcut(action);
            }
        }

        if self.has_active_project {
            self.advance_playback_clock();
            if self.is_playing {
                ctx.request_repaint_after(Duration::from_millis(8));
            }
        }

        // Handle client-side window edge resizing when using frameless decorations
        handle_window_resize(&ctx, ui.max_rect());

        // Top integrated Antigravity-style titlebar & classic menu bar
        self.show_top_bar(ui, &tokens);

        let space_pan_held = if self.has_active_project {
            space_pan_held
        } else {
            false
        };

        if !self.has_active_project {
            let mut welcome_actions = crate::welcome::WelcomeActions::default();
            egui::CentralPanel::no_frame().show(ui, |ui| {
                welcome_actions = show_welcome_screen(
                    ui,
                    &tokens,
                    self.language,
                    self.recent_projects.entries(),
                    &mut self.welcome_state,
                );
            });

            if welcome_actions.new_project {
                self.document_dialog.open_for_new_project_with_defaults(
                    self.language,
                    self.prefs.default_new_width,
                    self.prefs.default_new_height,
                    self.prefs.default_new_fps_num,
                    self.prefs.default_new_fps_den,
                    self.prefs.clip_to_stage_on_start,
                );
            }
            if welcome_actions.open_project {
                self.open_project_dialog();
            }
            if welcome_actions.open_demo {
                self.open_demo_project();
            }
            if let Some(path) = welcome_actions.open_recent {
                self.execute_project_transition(PendingProjectTransition::OpenRecentPath(path));
            }
            if let Some(path) = welcome_actions.remove_recent {
                self.recent_projects.remove_by_path(&path);
            }
            if welcome_actions.clear_recents {
                self.recent_projects.clear();
            }
            if let Some(path) = welcome_actions.restore_recovery {
                match self.load_from_path(&path) {
                    Ok(()) => {
                        self.project_path = None;
                        let _ = std::fs::remove_file(&path);
                        self.welcome_state.pending_recovery = None;
                    }
                    Err(err) => {
                        self.welcome_state.error = Some(WelcomeError {
                            message: format!(
                                "{}: {err}",
                                self.language.t(
                                    "Could not restore recovery snapshot",
                                    "No se pudo restaurar la copia de recuperación"
                                )
                            ),
                            failed_path: None,
                        });
                    }
                }
            }
            if let Some(path) = welcome_actions.discard_recovery {
                let _ = std::fs::remove_file(&path);
                self.welcome_state.pending_recovery = None;
            }

            // Handle OS drag-and-drop for `.clr` project files on the Welcome screen.
            let dropped_files = ctx.input(|i| i.raw.dropped_files.clone());
            for file in dropped_files {
                let p = file.path();
                let is_clr = p
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("clr"));
                if is_clr {
                    self.execute_project_transition(PendingProjectTransition::OpenRecentPath(
                        p.to_path_buf(),
                    ));
                    break;
                }
            }
            let is_hovering_files = ctx.input(|i| !i.raw.hovered_files.is_empty());
            if is_hovering_files {
                let layer_id = egui::LayerId::new(
                    egui::Order::Foreground,
                    egui::Id::NULL.with("celari_welcome_drop_hint"),
                );
                let painter = ctx.layer_painter(layer_id);
                let screen = ctx.content_rect();
                painter.rect_filled(
                    screen,
                    CornerRadius::ZERO,
                    Color32::from_rgba_unmultiplied(19, 21, 26, 150),
                );
                let banner = Rect::from_center_size(screen.center(), vec2(380.0, 80.0));
                painter.rect_filled(banner, CornerRadius::same(10), tokens.bg_elevated);
                painter.rect_stroke(
                    banner,
                    CornerRadius::same(10),
                    Stroke::new(2.0, tokens.accent),
                    egui::epaint::StrokeKind::Inside,
                );
                painter.text(
                    banner.center(),
                    egui::Align2::CENTER_CENTER,
                    self.language.t(
                        "Drop a .clr project file to open",
                        "Suelta un archivo .clr para abrirlo",
                    ),
                    egui::FontId::proportional(15.0),
                    tokens.text_primary,
                );
            }
        } else {

        // Left fixed 52 px toolbar & Right unified 264 px Inspector (hidden in Focus Mode `Tab` or via Ver menu)
        if !self.focus_mode {
            if self.show_toolbar {
                self.show_left_toolbar(ui, &tokens);
            }

            if self.is_right_panel_visible() {
                let show_props = self.show_properties;
                let show_lib = self.show_library;
                let mut sections_changed = false;
                let panel_resp = egui::Panel::right("celari_right_inspector")
                    .default_size(self.prefs.inspector_width.clamp(276.0, 360.0))
                    .min_size(276.0)
                    .max_size(360.0)
                    .resizable(true)
                    .frame(
                        egui::Frame::NONE
                            .fill(tokens.bg_panel)
                            .stroke(Stroke::new(1.0, tokens.divider_color()))
                            .inner_margin(egui::Margin::same(8)),
                    )
                    .show(ui, |ui| {
                        let insp_actions = self.inspector_panel.show_with_external_libraries(
                            ui,
                            &tokens,
                            self.language,
                            &mut self.project,
                            &mut self.history,
                            &mut self.tools,
                            &self.bitmaps,
                            &self.waveforms,
                            &self.external_libraries,
                            self.scene_idx,
                            self.timeline_panel.active_layer_idx,
                            self.current_frame,
                            show_props,
                            show_lib,
                        );
                        sections_changed = insp_actions.sections_changed;
                        if insp_actions.import_audio {
                            self.import_audio_dialog();
                        }
                        if insp_actions.import_bitmap {
                            self.import_bitmap_dialog();
                        }
                        if insp_actions.import_background_image {
                            self.import_bitmap_as_role_dialog(ImagePlacementRole::Background);
                        }
                        if insp_actions.import_guide_image {
                            self.import_bitmap_as_role_dialog(ImagePlacementRole::Guide);
                        }
                        if insp_actions.import_svg {
                            self.import_svg_dialog();
                        }
                        if let Some((sym_id, inst_tr)) = insp_actions.edit_symbol_in_place {
                            self.enter_symbol_edit(sym_id, inst_tr);
                        }
                        if insp_actions.break_apart_selection {
                            self.handle_shortcut(ShortcutAction::BreakApartSymbol);
                        }
                        if let Some((asset_id, role, fit)) = insp_actions.place_bitmap_role
                            && let Err(err) = self.place_bitmap_as_role(asset_id, role, fit)
                        {
                            self.status_message = Some(err);
                        }
                        if insp_actions.open_document_settings {
                            self.document_dialog
                                .open_for_project(&self.project, self.stage.clip_to_stage);
                        }
                        if insp_actions.stage_resized {
                            self.stage.coords.set_stage_size(
                                self.project.settings.width,
                                self.project.settings.height,
                            );
                            self.sync_recovery_snapshot();
                        }
                        if insp_actions.open_external_library {
                            self.open_external_library_dialog();
                        }
                        if insp_actions.save_library_master {
                            self.save_library_master_dialog();
                        }
                        if let Some((lib_id, src_sym_id, linked, instantiate)) =
                            insp_actions.import_external_symbol
                        {
                            match self.import_external_symbol(lib_id, src_sym_id, linked, instantiate)
                            {
                                Ok(_) => {}
                                Err(err) => self.status_message = Some(err),
                            }
                        }
                        if let Some((lib_id, linked)) = insp_actions.import_external_palette {
                            match self.import_external_palette(lib_id, linked) {
                                Ok(n) => {
                                    self.status_message = Some(match self.language {
                                        Language::English => format!(
                                            "{n} swatches imported from master library"
                                        ),
                                        Language::Spanish => format!(
                                            "{n} colores importados desde la biblioteca maestra"
                                        ),
                                    });
                                }
                                Err(err) => self.status_message = Some(err),
                            }
                        }
                        if insp_actions.sync_all_external_libraries {
                            match self.sync_external_libraries(None) {
                                Ok((syms, sws)) => {
                                    self.status_message = Some(match self.language {
                                        Language::English => format!(
                                            "Synced {syms} symbols and {sws} swatches from master libraries"
                                        ),
                                        Language::Spanish => format!(
                                            "Sincronizados {syms} símbolos y {sws} colores desde bibliotecas maestras"
                                        ),
                                    });
                                }
                                Err(err) => self.status_message = Some(err),
                            }
                        }
                        if let Some(sym_id) = insp_actions.sync_single_symbol {
                            match self.sync_external_libraries(Some(sym_id)) {
                                Ok((syms, _)) => {
                                    self.status_message = Some(match self.language {
                                        Language::English => format!(
                                            "Symbol synced ({syms} updated)"
                                        ),
                                        Language::Spanish => format!(
                                            "Símbolo sincronizado ({syms} actualizados)"
                                        ),
                                    });
                                }
                                Err(err) => self.status_message = Some(err),
                            }
                        }
                        if let Some(sym_id) = insp_actions.unlink_symbol {
                            self.unlink_symbol(sym_id);
                        }
                        if let Some(lib_id) = insp_actions.close_external_library {
                            self.external_libraries.retain(|l| l.id != lib_id);
                            self.inspector_panel.library_source = LibraryViewSource::Local;
                        }
                        if let Some(msg) = insp_actions.status_message {
                            self.status_message = Some(msg);
                        }
                        if let Some(drag_item) = insp_actions.start_drag {
                            self.active_library_drag = Some(drag_item);
                        }
                    });
                let new_w = panel_resp.response.rect.width().clamp(276.0, 360.0);
                let width_changed = (new_w - self.prefs.inspector_width).abs() > 1.0;
                if width_changed && !ctx.input(|i| i.pointer.primary_down()) {
                    self.prefs.inspector_width = new_w;
                    self.save_current_preferences();
                } else if sections_changed {
                    self.save_current_preferences();
                }
            }
        }

        // Central dock area hosting Stage + dockable Timeline (egui_dock 0.22)
        let mut dock_state = std::mem::replace(&mut self.dock_state, DockState::new(Vec::new()));
        let dock_style = tokens.dock_style(ui.style().as_ref());

        let mut timeline_actions = crate::timeline_ui::TimelineUiActions::default();
        let mut stage_modified = false;
        let mut stage_context_action: Option<StageContextAction> = None;
        let mut dropped_library_at: Option<kurbo::Point> = None;

        egui::CentralPanel::no_frame().show(ui, |ui| {
            let mut viewer = CelariTabViewer {
                app: self,
                tokens: &tokens,
                space_pan_held,
                timeline_actions: &mut timeline_actions,
                stage_modified: &mut stage_modified,
                stage_context_action: &mut stage_context_action,
                dropped_library_at: &mut dropped_library_at,
            };
            DockArea::new(&mut dock_state)
                .style(dock_style)
                .show_leaf_close_all_buttons(false)
                .show_leaf_collapse_buttons(false)
                .show_inside(ui, &mut viewer);
        });

        self.dock_state = dock_state;
        self.show_timeline = self.dock_state.find_tab(&DockTab::Timeline).is_some();

        // Handle Library drag-and-drop preview & completion.
        if let Some(world_pt) = dropped_library_at {
            if let Some(item) = self.active_library_drag.take() {
                self.drop_library_item_at(item, world_pt);
                stage_modified = true;
            }
        } else if let Some(ref drag_item) = self.active_library_drag {
            if ctx.input(|i| i.pointer.primary_released() || !i.pointer.primary_down()) {
                self.active_library_drag = None;
            } else {
                ctx.set_cursor_icon(CursorIcon::Grabbing);
                if let Some(ptr) = ctx.input(|i| i.pointer.latest_pos()) {
                    paint_library_drag_ghost(&ctx, &tokens, drag_item, ptr);
                }
            }
        }

        if let Some(ctx_act) = stage_context_action {
            self.handle_stage_context_action(ctx_act);
            stage_modified = true;
        }
        if stage_modified {
            self.sync_active_symbol_edit();
            self.sync_recovery_snapshot();
        }
        if timeline_actions.toggle_play {
            self.toggle_play();
        }
        if let Some(frame) = timeline_actions.scrub_to_frame {
            if self.is_playing {
                self.pause_playback();
            }
            self.seek_and_scrub(frame);
        }
        if timeline_actions.request_import_audio {
            self.import_audio_dialog();
        }
        if timeline_actions.request_import_background {
            self.import_bitmap_as_role_dialog(ImagePlacementRole::Background);
        }
        if timeline_actions.request_import_guide {
            self.import_bitmap_as_role_dialog(ImagePlacementRole::Guide);
        }

        // Handle OS drag-and-drop image import.
        let dropped_files = ctx.input(|i| i.raw.dropped_files.clone());
        for file in dropped_files {
            let p = file.path();
            let file_name = p
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "image".to_string());
            let ext = p
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_ascii_lowercase());
            if ext.as_deref() == Some("clr") {
                self.request_project_transition(PendingProjectTransition::OpenRecentPath(
                    p.to_path_buf(),
                ));
                continue;
            }
            let is_image = ext
                .as_deref()
                .is_some_and(|e| SUPPORTED_IMAGE_EXTENSIONS.contains(&e));
            if !is_image {
                continue;
            }
            match std::fs::read(p) {
                Ok(bytes) => match self.import_bitmap_bytes(file_name.clone(), ext.as_deref(), bytes)
                {
                    Ok(id) => {
                        self.pending_dropped_bitmap = Some((id, file_name));
                    }
                    Err(err) => {
                        self.status_message = Some(format!(
                            "{}: {err}",
                            self.language
                                .t("Unsupported image format", "Formato de imagen no soportado")
                        ));
                    }
                },
                Err(err) => {
                    self.status_message = Some(format!(
                        "{}: {err}",
                        self.language.t("Failed to read image", "Error leyendo imagen")
                    ));
                }
            }
        }

        // Subtle translucent drop-hint overlay while hovering files over the window.
        let is_hovering_files = ctx.input(|i| !i.raw.hovered_files.is_empty());
        if is_hovering_files {
            let layer_id = egui::LayerId::new(
                egui::Order::Foreground,
                egui::Id::NULL.with("celari_file_drop_hint"),
            );
            let painter = ctx.layer_painter(layer_id);
            let screen = ctx.content_rect();
            painter.rect_filled(
                screen,
                CornerRadius::ZERO,
                Color32::from_rgba_unmultiplied(19, 21, 26, 150),
            );
            let banner = Rect::from_center_size(screen.center(), vec2(420.0, 88.0));
            painter.rect_filled(banner, CornerRadius::same(10), tokens.bg_elevated);
            painter.rect_stroke(
                banner,
                CornerRadius::same(10),
                Stroke::new(2.0, tokens.accent),
                egui::epaint::StrokeKind::Inside,
            );
            painter.text(
                banner.center(),
                egui::Align2::CENTER_CENTER,
                self.language.t(
                    "Drop image to use as Background or Guide",
                    "Suelta la imagen para usarla como Fondo o Guía",
                ),
                egui::FontId::proportional(15.0),
                tokens.text_primary,
            );
        }

        // Modal asking how to place a dropped image.
        if let Some((dropped_id, dropped_name)) = self.pending_dropped_bitmap.clone() {
            let mut open = true;
            let mut close_modal = false;
            let lang = self.language;
            egui::Window::new(lang.t("Place Dropped Image", "Colocar imagen soltada"))
                .id(egui::Id::NULL.with("celari_dropped_image_modal"))
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, vec2(0.0, 0.0))
                .show(&ctx, |ui| {
                    ui.set_min_width(320.0);
                    ui.label(
                        RichText::new(&dropped_name)
                            .strong()
                            .color(tokens.text_primary),
                    );
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(lang.t(
                            "How would you like to use this image?",
                            "¿Cómo quieres usar esta imagen?",
                        ))
                        .size(12.0)
                        .color(tokens.text_secondary),
                    );
                    ui.add_space(8.0);
                    if ui
                        .add_sized(
                            vec2(ui.available_width(), 28.0),
                            egui::Button::new(
                                lang.t("Use as Scene Background", "Usar como fondo de escena"),
                            ),
                        )
                        .clicked()
                    {
                        if let Err(err) = self.place_bitmap_as_role(
                            dropped_id,
                            ImagePlacementRole::Background,
                            ImageFitMode::Cover,
                        ) {
                            self.status_message = Some(err);
                        }
                        close_modal = true;
                    }
                    ui.add_space(4.0);
                    if ui
                        .add_sized(
                            vec2(ui.available_width(), 28.0),
                            egui::Button::new(lang.t(
                                "Use as Drawing Guide (not exported)",
                                "Usar como guía de dibujo (no se exporta)",
                            )),
                        )
                        .clicked()
                    {
                        if let Err(err) = self.place_bitmap_as_role(
                            dropped_id,
                            ImagePlacementRole::Guide,
                            ImageFitMode::Contain,
                        ) {
                            self.status_message = Some(err);
                        }
                        close_modal = true;
                    }
                    ui.add_space(4.0);
                    if ui
                        .add_sized(
                            vec2(ui.available_width(), 26.0),
                            egui::Button::new(
                                lang.t("Place on Active Layer", "Colocar en la capa actual"),
                            ),
                        )
                        .clicked()
                    {
                        if let Some(meta) =
                            self.project.library.bitmap_assets.get(&dropped_id).cloned()
                            && let Some((sid, lid)) = self.active_scene_layer_ids()
                        {
                            let tr = compute_image_stage_transform(
                                meta.width,
                                meta.height,
                                self.project.settings.width,
                                self.project.settings.height,
                                ImageFitMode::Contain,
                            );
                            let bmp = BitmapInstance {
                                id: celari_model::ElementId::new(),
                                asset_id: dropped_id,
                                transform: tr,
                                color_effect: ColorEffect::default(),
                                blend_mode: BlendMode::Normal,
                            };
                            let bmp_id = bmp.id;
                            let cmd = AddElementCommand::new(
                                sid,
                                lid,
                                self.current_frame,
                                DisplayElement::BitmapInstance(bmp),
                            );
                            if self.history.execute(Box::new(cmd), &mut self.project).is_ok() {
                                self.tools.select_only(bmp_id);
                                self.tools.active_tool = ToolKind::Selection;
                                self.sync_recovery_snapshot();
                            }
                        }
                        close_modal = true;
                    }
                    ui.add_space(4.0);
                    if ui
                        .add_sized(
                            vec2(ui.available_width(), 24.0),
                            egui::Button::new(
                                lang.t("Keep in Library Only", "Solo guardar en Biblioteca"),
                            ),
                        )
                        .clicked()
                    {
                        close_modal = true;
                    }
                });
            if close_modal || !open {
                self.pending_dropped_bitmap = None;
            }
        }

        // Floating Flash-style Scene Manager panel (Shift+F2)
        if let Some(scene_act) =
            self.scene_panel
                .show(&ctx, &tokens, self.language, &self.project, self.scene_idx)
        {
            self.handle_scene_action(scene_act);
        }

        // Background export modal
        self.export_dialog.show(
            &ctx,
            &tokens,
            self.language,
            &self.project,
            self.scene_idx,
            &self.audio_sources,
            &self.bitmaps,
        );
        } // end if self.has_active_project

        // Settings dialog (available on both Welcome and Editor)
        self.show_settings_dialog(&ctx, &tokens);

        // New Project / Document properties dialog (Ctrl+J / Ctrl+N)
        if let Some(apply) = self.document_dialog.show(
            &ctx,
            &tokens,
            self.language,
            &self.project,
            self.scene_idx,
            self.current_frame,
        ) {
            if apply.is_new_project {
                self.create_project_with_settings(
                    apply.settings,
                    apply.metadata,
                    apply.clip_to_stage,
                );
            } else {
                let dims_changed = apply.settings.width != self.project.settings.width
                    || apply.settings.height != self.project.settings.height;
                self.stage.clip_to_stage = apply.clip_to_stage;
                let cmd = UpdateDocumentSettingsCommand::new(
                    apply.settings,
                    apply.metadata,
                    apply.anchor,
                    apply.scale_content,
                );
                match self.history.execute(Box::new(cmd), &mut self.project) {
                    Ok(()) => {
                        self.stage.coords.set_stage_size(
                            self.project.settings.width,
                            self.project.settings.height,
                        );
                        if dims_changed {
                            self.stage.coords.fit_stage(28.0);
                        }
                        self.sync_audio_tracks();
                        self.sync_recovery_snapshot();
                        self.status_message = Some(match self.language {
                            Language::English => format!(
                                "Document updated: {}×{} px · {:.2} FPS",
                                self.project.settings.width,
                                self.project.settings.height,
                                self.project.settings.fps.as_f64()
                            ),
                            Language::Spanish => format!(
                                "Documento actualizado: {}×{} px · {:.2} FPS",
                                self.project.settings.width,
                                self.project.settings.height,
                                self.project.settings.fps.as_f64()
                            ),
                        });
                    }
                    Err(err) => {
                        self.status_message = Some(format!(
                            "{}: {err}",
                            self.language
                                .t("Failed to update document", "Error al actualizar documento")
                        ));
                    }
                }
            }
        }

        // Unsaved changes confirmation dialog
        self.show_unsaved_changes_modal(&ctx, &tokens);
    }

    fn show_unsaved_changes_modal(&mut self, ctx: &egui::Context, tokens: &ThemeTokens) {
        let Some(transition) = self.pending_transition.clone() else {
            return;
        };
        let lang = self.language;
        let is_dark = tokens.mode == ThemeMode::GrafitoSuave;
        let mut choice: Option<&'static str> = None;

        egui::Window::new(lang.t("Unsaved Changes", "Cambios sin guardar"))
            .id(egui::Id::NULL.with("celari_unsaved_changes_modal"))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .show(ctx, |ui| {
                ui.set_width(380.0);
                ui.add_space(4.0);
                ui.label(
                    RichText::new(match (&transition, lang) {
                        (PendingProjectTransition::QuitApp, Language::English) => format!(
                            "\"{}\" has unsaved changes. Do you want to save before closing Celari?",
                            self.project.metadata.title
                        ),
                        (PendingProjectTransition::QuitApp, Language::Spanish) => format!(
                            "\"{}\" tiene cambios sin guardar. ¿Quieres guardar antes de cerrar Celari?",
                            self.project.metadata.title
                        ),
                        (_, Language::English) => format!(
                            "\"{}\" has unsaved changes. Do you want to save before continuing?",
                            self.project.metadata.title
                        ),
                        (_, Language::Spanish) => format!(
                            "\"{}\" tiene cambios sin guardar. ¿Quieres guardar antes de continuar?",
                            self.project.metadata.title
                        ),
                    })
                    .size(13.0)
                    .color(tokens.text_primary),
                );
                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        let save_btn = egui::Button::new(
                            RichText::new(lang.t("Save", "Guardar")).strong().color(
                                if is_dark {
                                    Color32::from_rgb(0x13, 0x15, 0x1A)
                                } else {
                                    Color32::WHITE
                                },
                            ),
                        )
                        .fill(tokens.accent)
                        .stroke(Stroke::NONE);
                        if ui.add(save_btn).clicked() {
                            choice = Some("save");
                        }
                        if ui.button(lang.t("Discard", "Descartar")).clicked() {
                            choice = Some("discard");
                        }
                        if ui.button(lang.t("Cancel", "Cancelar")).clicked() {
                            choice = Some("cancel");
                        }
                    });
                });
            });

        match choice {
            Some("save") => {
                self.save_dialog_or_current();
                if !self.has_unsaved_changes() {
                    self.pending_transition = None;
                    if transition == PendingProjectTransition::QuitApp {
                        self.allow_close = true;
                        ctx.send_viewport_cmd(ViewportCommand::Close);
                    } else {
                        self.execute_project_transition(transition);
                    }
                }
            }
            Some("discard") => {
                self.pending_transition = None;
                if transition == PendingProjectTransition::QuitApp {
                    self.history.mark_saved();
                    for entry in &mut self.symbol_edit_stack {
                        entry.parent_history.mark_saved();
                    }
                    self.allow_close = true;
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                } else {
                    self.execute_project_transition(transition);
                }
            }
            Some("cancel") => {
                self.pending_transition = None;
            }
            _ => {}
        }
    }
}

impl eframe::App for CelariApp {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.show_ui(ui);
    }
}

struct CelariTabViewer<'a> {
    app: &'a mut CelariApp,
    tokens: &'a ThemeTokens,
    space_pan_held: bool,
    timeline_actions: &'a mut crate::timeline_ui::TimelineUiActions,
    stage_modified: &'a mut bool,
    stage_context_action: &'a mut Option<StageContextAction>,
    dropped_library_at: &'a mut Option<kurbo::Point>,
}

impl TabViewer for CelariTabViewer<'_> {
    type Tab = DockTab;

    fn id(&mut self, tab: &mut Self::Tab) -> egui::Id {
        match tab {
            DockTab::Stage => egui::Id::NULL.with("celari_tab_stage"),
            DockTab::Timeline => egui::Id::NULL.with("celari_tab_timeline"),
        }
    }

    fn title(&mut self, tab: &mut Self::Tab) -> egui::WidgetText {
        let lang = self.app.language;
        match tab {
            DockTab::Stage => lang.t("Stage", "Escenario").into(),
            DockTab::Timeline => lang.t("Timeline", "Línea de Tiempo").into(),
        }
    }

    fn is_closeable(&self, tab: &Self::Tab) -> bool {
        matches!(tab, DockTab::Timeline)
    }

    fn scroll_bars(&self, _tab: &Self::Tab) -> [bool; 2] {
        [false, false]
    }

    fn ui(&mut self, ui: &mut Ui, tab: &mut Self::Tab) {
        match tab {
            DockTab::Stage => {
                let mut exit_to_depth: Option<usize> = None;
                if self.app.is_editing_symbol() {
                    let lang = self.app.language;
                    let root_name = self
                        .app
                        .project
                        .scenes
                        .first()
                        .map(|s| s.name.as_str())
                        .unwrap_or("Scene 1");
                    egui::Frame::NONE
                        .fill(self.tokens.bg_panel)
                        .stroke(Stroke::new(1.0, self.tokens.divider_color()))
                        .inner_margin(egui::Margin::symmetric(10, 4))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                if ui.small_button(format!("← {root_name}")).clicked() {
                                    exit_to_depth = Some(0);
                                }
                                for (i, entry) in self.app.symbol_edit_stack.iter().enumerate() {
                                    ui.label(
                                        RichText::new("›")
                                            .color(self.tokens.text_muted),
                                    );
                                    if i + 1 < self.app.symbol_edit_stack.len() {
                                        if ui.small_button(&entry.symbol_name).clicked() {
                                            exit_to_depth = Some(i + 1);
                                        }
                                    } else {
                                        ui.label(
                                            RichText::new(&entry.symbol_name)
                                                .strong()
                                                .color(self.tokens.accent),
                                        );
                                    }
                                }
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui
                                            .small_button(lang.t("Exit (Esc)", "Salir (Esc)"))
                                            .clicked()
                                        {
                                            exit_to_depth =
                                                Some(self.app.symbol_edit_stack.len() - 1);
                                        }
                                        ui.add_space(6.0);
                                        let ctx_on = self.app.stage.show_symbol_context;
                                        if ui
                                            .selectable_label(
                                                ctx_on,
                                                lang.t("Context", "Contexto"),
                                            )
                                            .on_hover_text(lang.t(
                                                "Show dimmed parent scene behind symbol",
                                                "Mostrar escenario padre atenuado detrás del símbolo",
                                            ))
                                            .clicked()
                                        {
                                            self.app.stage.show_symbol_context = !ctx_on;
                                        }
                                    },
                                );
                            });
                        });
                    if !ui.ctx().egui_wants_keyboard_input()
                        && !self.app.tools.is_dragging()
                        && !self.app.tools.has_active_pen()
                        && !self.app.tools.has_active_polyline()
                        && !self.app.tools.has_active_poly_lasso()
                        && ui.input(|i| i.key_pressed(egui::Key::Escape))
                    {
                        exit_to_depth = Some(self.app.symbol_edit_stack.len() - 1);
                    }
                }
                if let Some(depth) = exit_to_depth {
                    self.app.exit_symbol_edit_to_depth(depth);
                }
                let symbol_parent_ctx = self.app.symbol_edit_stack.last().map(|entry| {
                    SymbolParentContext {
                        parent_scene_idx: entry.return_scene_idx,
                        parent_frame: entry.return_frame,
                        instance_transform: entry.instance_transform,
                    }
                });
                let library_drag_active = self.app.active_library_drag.is_some();

                // Reserve 24 px compact status bar at the bottom of the Stage tab.
                let status_h = 24.0_f32;
                let total_rect = ui.available_rect_before_wrap();
                let stage_h = (total_rect.height() - status_h).max(32.0);
                let stage_rect = Rect::from_min_size(total_rect.min, vec2(total_rect.width(), stage_h));
                let status_rect = Rect::from_min_max(
                    egui::pos2(total_rect.left(), stage_rect.bottom()),
                    total_rect.max,
                );

                let mut stage_ui = ui.new_child(egui::UiBuilder::new().max_rect(stage_rect));
                let res = self.app.stage.show_with_context(
                    &mut stage_ui,
                    self.tokens,
                    self.app.language,
                    &mut self.app.project,
                    &mut self.app.history,
                    &mut self.app.tools,
                    &self.app.bitmaps,
                    self.app.scene_idx,
                    self.app.timeline_panel.active_layer_idx,
                    self.app.current_frame,
                    &self.app.onion_skin,
                    self.space_pan_held,
                    self.app.is_playing,
                    library_drag_active,
                    symbol_parent_ctx,
                );
                *self.stage_modified |= res.modified;
                if res.context_action.is_some() {
                    *self.stage_context_action = res.context_action;
                }
                if res.dropped_library_at.is_some() {
                    *self.dropped_library_at = res.dropped_library_at;
                }

                // Bottom 24 px Stage status bar.
                let mut status_ui = ui.new_child(egui::UiBuilder::new().max_rect(status_rect));
                let lang = self.app.language;
                egui::Frame::NONE
                    .fill(self.tokens.bg_panel)
                    .stroke(Stroke::new(1.0, self.tokens.divider_color()))
                    .inner_margin(egui::Margin::symmetric(8, 2))
                    .show(&mut status_ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(tool_status_hint(self.app.tools.active_tool, lang))
                                    .size(10.5)
                                    .color(self.tokens.text_secondary),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    // Zoom menu
                                    let zoom_pct =
                                        format!("{:.0}%", self.app.stage.coords.zoom * 100.0);
                                    ui.menu_button(
                                        RichText::new(zoom_pct).monospace().size(10.5),
                                        |ui| {
                                            if ui
                                                .button(lang.t("Fit Stage", "Ajustar"))
                                                .clicked()
                                            {
                                                self.app.stage.coords.fit_stage(28.0);
                                                ui.close();
                                            }
                                            for (pct, z) in
                                                [("50%", 0.5_f64), ("100%", 1.0), ("200%", 2.0)]
                                            {
                                                if ui.button(pct).clicked() {
                                                    self.app.stage.coords.zoom = z;
                                                    ui.close();
                                                }
                                            }
                                        },
                                    );
                                    // Flip H quick toggle
                                    let flip_on = self.app.stage.coords.flip_x;
                                    if ui
                                        .selectable_label(
                                            flip_on,
                                            RichText::new(lang.t("Flip H", "Espejo H")).size(10.5),
                                        )
                                        .on_hover_text(lang.t(
                                            "Flip canvas view horizontally",
                                            "Voltear vista del lienzo horizontalmente",
                                        ))
                                        .clicked()
                                    {
                                        self.app.stage.coords.flip_x = !flip_on;
                                    }
                                    // Rotation badge / reset
                                    let deg = self.app.stage.coords.rotation_rad.to_degrees();
                                    let rot_lbl = format!("{deg:.0}°");
                                    if ui
                                        .selectable_label(
                                            deg.abs() > 0.5,
                                            RichText::new(rot_lbl).monospace().size(10.5),
                                        )
                                        .on_hover_text(lang.t(
                                            "Reset canvas rotation (Shift+Space+Drag to rotate)",
                                            "Restablecer rotación (Shift+Espacio+Arrastrar para rotar)",
                                        ))
                                        .clicked()
                                    {
                                        self.app.stage.coords.reset_rotation();
                                    }
                                    // Grid toggle
                                    let grid_on = self.app.tools.snap.show_grid;
                                    if ui
                                        .selectable_label(
                                            grid_on,
                                            RichText::new(lang.t("Grid", "Rejilla")).size(10.5),
                                        )
                                        .on_hover_text(lang.t(
                                            "Toggle grid (Ctrl+Alt+G)",
                                            "Mostrar/ocultar rejilla (Ctrl+Alt+G)",
                                        ))
                                        .clicked()
                                    {
                                        self.app.tools.snap.show_grid = !grid_on;
                                    }
                                    // Mrg / Obj (J) pill
                                    let obj_on = self.app.tools.settings.object_drawing;
                                    if ui
                                        .selectable_label(
                                            obj_on,
                                            RichText::new(if obj_on {
                                                "Obj (J)"
                                            } else {
                                                "Mrg (J)"
                                            })
                                            .size(10.5),
                                        )
                                        .on_hover_text(lang.t(
                                            "Toggle Merge Drawing / Object Drawing (J)",
                                            "Alternar Dibujo Combinado / Dibujo de Objetos (J)",
                                        ))
                                        .clicked()
                                    {
                                        self.app.handle_shortcut(ShortcutAction::ToggleObjectDrawing);
                                    }
                                },
                            );
                        });
                    });
            }
            DockTab::Timeline => {
                let act = self.app.timeline_panel.show(
                    ui,
                    self.tokens,
                    self.app.language,
                    &mut self.app.project,
                    &mut self.app.history,
                    self.app.scene_idx,
                    &mut self.app.current_frame,
                    self.app.is_playing,
                    &mut self.app.onion_skin,
                    &self.app.waveforms,
                );
                if act.toggle_play {
                    self.timeline_actions.toggle_play = true;
                }
                if act.scrub_to_frame.is_some() {
                    self.timeline_actions.scrub_to_frame = act.scrub_to_frame;
                }
                if act.request_import_audio {
                    self.timeline_actions.request_import_audio = true;
                }
                if act.request_import_background {
                    self.timeline_actions.request_import_background = true;
                }
                if act.request_import_guide {
                    self.timeline_actions.request_import_guide = true;
                }
            }
        }
    }
}

/// Paints a floating thumbnail ghost following the cursor while dragging from Library to Stage.
fn paint_library_drag_ghost(
    ctx: &egui::Context,
    tokens: &ThemeTokens,
    item: &LibraryDragItem,
    cursor: egui::Pos2,
) {
    let (name, tex_id) = match item {
        LibraryDragItem::Symbol { name, tex_id, .. } => (name.as_str(), *tex_id),
        LibraryDragItem::Bitmap { name, tex_id, .. } => (name.as_str(), *tex_id),
    };
    let layer_id = egui::LayerId::new(
        egui::Order::Tooltip,
        egui::Id::NULL.with("celari_lib_drag_ghost"),
    );
    let painter = ctx.layer_painter(layer_id);
    let card_size = vec2(84.0, 74.0);
    let card_rect = Rect::from_min_size(pos2(cursor.x + 12.0, cursor.y + 12.0), card_size);

    let bg = Color32::from_rgba_unmultiplied(
        tokens.bg_elevated.r(),
        tokens.bg_elevated.g(),
        tokens.bg_elevated.b(),
        232,
    );
    painter.rect_filled(card_rect, CornerRadius::same(8), bg);
    painter.rect_stroke(
        card_rect,
        CornerRadius::same(8),
        Stroke::new(1.5, tokens.accent),
        egui::epaint::StrokeKind::Inside,
    );

    let thumb_rect = Rect::from_min_size(
        pos2(card_rect.left() + 10.0, card_rect.top() + 6.0),
        vec2(64.0, 46.0),
    );
    painter.rect_filled(thumb_rect, CornerRadius::same(4), tokens.bg_canvas);
    if let Some(tid) = tex_id {
        painter.image(
            tid,
            thumb_rect.shrink(1.0),
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            Color32::WHITE,
        );
    }
    painter.text(
        pos2(card_rect.center().x, card_rect.bottom() - 10.0),
        egui::Align2::CENTER_CENTER,
        name,
        egui::FontId::proportional(10.5),
        tokens.text_primary,
    );
}

/// Menu item helper with optional right-aligned shortcut text.
fn tool_status_hint(tool: ToolKind, lang: Language) -> &'static str {
    match tool {
        ToolKind::Selection => lang.t(
            "V: Click select · Drag edge to bend · Double-click Merge/Symbol/Text · Space pan",
            "V: Clic selecciona · Arrastra borde para curvar · Doble clic en Combinado/Símbolo/Texto · Espacio desplaza",
        ),
        ToolKind::Subselection => lang.t(
            "A: Drag nodes/handles · Alt breaks tangent · Double-click anchor toggles corner/smooth",
            "A: Arrastra nodos/manejadores · Alt rompe tangente · Doble clic alterna esquina/suave",
        ),
        ToolKind::FreeTransform => lang.t(
            "Q: Corners scale · Edges skew · Top handle rotates · Center moves pivot",
            "Q: Esquinas escalan · Bordes sesgan · Tirador superior rota · Centro mueve pivote",
        ),
        ToolKind::Lasso => lang.t(
            "L: Draw loop to select · Shift adds to selection · Esc cancels polygon",
            "L: Traza lazo para seleccionar · Shift suma · Esc cancela polígono",
        ),
        ToolKind::Pen => lang.t(
            "P: Click corner · Drag curve · Alt breaks tangent · Enter finishes · Esc cancels",
            "P: Clic esquina · Arrastra curva · Alt rompe tangente · Enter termina · Esc cancela",
        ),
        ToolKind::Pencil => lang.t(
            "Y: Freehand vector stroke · Auto-close near start · J toggles Merge/Object",
            "Y: Trazo vectorial libre · Auto-cierre cerca del inicio · J alterna Mrg/Obj",
        ),
        ToolKind::Brush => lang.t(
            "B: Pressure-sensitive brush · Shift+Space+Drag rotates canvas",
            "B: Pincel sensible a presión · Shift+Espacio+Arrastrar rota lienzo",
        ),
        ToolKind::Line => lang.t(
            "N: Drag straight line · Hold Shift for 45° snap",
            "N: Arrastra línea recta · Mantén Shift para ángulos de 45°",
        ),
        ToolKind::Oval => lang.t(
            "O: Drag oval · Hold Shift for perfect circle",
            "O: Arrastra óvalo · Mantén Shift para círculo perfecto",
        ),
        ToolKind::Rectangle => lang.t(
            "R: Drag rectangle · Hold Shift for square",
            "R: Arrastra rectángulo · Mantén Shift para cuadrado",
        ),
        ToolKind::Polystar => lang.t(
            "G: Drag polygon/star · Adjust sides in Tool tab",
            "G: Arrastra polígono/estrella · Ajusta lados en Herramienta",
        ),
        ToolKind::Text => lang.t(
            "T: Click to add text · Ctrl+Enter commits · Esc cancels",
            "T: Clic para añadir texto · Ctrl+Enter confirma · Esc cancela",
        ),
        ToolKind::PaintBucket => lang.t(
            "K: Click inside closed shape or strokes to fill",
            "K: Clic dentro de forma cerrada o trazos para rellenar",
        ),
        ToolKind::InkBottle => lang.t(
            "S: Click shape to apply active stroke style",
            "S: Clic en forma para aplicar el estilo de trazo actual",
        ),
        ToolKind::Eyedropper => lang.t(
            "I: Click any shape to sample fill and stroke style",
            "I: Clic en cualquier forma para copiar relleno y trazo",
        ),
        ToolKind::GradientTransform => lang.t(
            "F: Drag gradient Start/End or Center/Radius handles",
            "F: Arrastra tiradores de Inicio/Fin o Centro/Radio del degradado",
        ),
        ToolKind::WidthTool => lang.t(
            "U: Drag stroke edge to widen/pinch · Alt adjusts one side",
            "U: Arrastra borde de trazo para ensanchar/estrechar · Alt un solo lado",
        ),
        ToolKind::Eraser => lang.t(
            "E: Drag to erase · Change mode in Tool tab",
            "E: Arrastra para borrar · Cambia modo en Herramienta",
        ),
    }
}

fn settings_heading(ui: &mut Ui, tokens: &ThemeTokens, text: &str) {
    ui.label(
        RichText::new(text)
            .strong()
            .size(12.5)
            .color(tokens.text_primary),
    );
    ui.add_space(4.0);
}

fn menu_row_button(ui: &mut Ui, label: &str, shortcut: &str) -> bool {
    let btn = if shortcut.is_empty() {
        egui::Button::new(label)
    } else {
        egui::Button::new(label).shortcut_text(shortcut)
    };
    ui.add(btn).clicked()
}

/// Paints a subtle 14 px vertical hairline divider inside the integrated titlebar.
fn paint_subtle_divider(ui: &mut Ui, tokens: &ThemeTokens) {
    let (rect, _) = ui.allocate_exact_size(vec2(1.0, 14.0), Sense::hover());
    ui.painter_at(rect).line_segment(
        [rect.center_top(), rect.center_bottom()],
        Stroke::new(1.0, tokens.divider_color()),
    );
}

/// Monochrome Antigravity-style panel layout toggle button (no heavy orange background box).
fn titlebar_panel_toggle_button(
    ui: &mut Ui,
    tokens: &ThemeTokens,
    active: bool,
    tooltip: &str,
    paint: impl FnOnce(&egui::Painter, egui::Pos2, Color32),
) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::click());
    let hovered = resp.hovered();

    let bg = if hovered {
        tokens.bg_hover
    } else {
        Color32::TRANSPARENT
    };
    let fg = if hovered || active {
        tokens.text_primary
    } else {
        tokens.text_muted
    };

    let painter = ui.painter_at(rect);
    if bg != Color32::TRANSPARENT {
        painter.rect_filled(rect, CornerRadius::same(5), bg);
    }
    paint(&painter, rect.center(), fg);

    resp.on_hover_text(tooltip).clicked()
}

/// Sleek flat Antigravity-style icon button for the top bar.
fn titlebar_icon_button(
    ui: &mut Ui,
    tokens: &ThemeTokens,
    size: egui::Vec2,
    enabled: bool,
    active: bool,
    tooltip: &str,
    paint: impl FnOnce(&egui::Painter, egui::Pos2, Color32),
) -> bool {
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(size, sense);

    let bg = if !enabled {
        Color32::TRANSPARENT
    } else if active {
        Color32::from_rgba_unmultiplied(tokens.accent.r(), tokens.accent.g(), tokens.accent.b(), 30)
    } else if resp.hovered() {
        tokens.bg_hover
    } else {
        Color32::TRANSPARENT
    };

    let fg = if !enabled {
        tokens.text_muted
    } else if active {
        tokens.accent
    } else if resp.hovered() {
        tokens.text_primary
    } else {
        tokens.text_secondary
    };

    let painter = ui.painter_at(rect);
    if bg != Color32::TRANSPARENT {
        painter.rect_filled(rect, CornerRadius::same(5), bg);
    }
    paint(&painter, rect.center(), fg);

    let resp = resp.on_hover_text(tooltip);
    enabled && resp.clicked()
}

/// Minimalist frameless window control button (`—`, `□`, `×`).
fn window_control_button(
    ui: &mut Ui,
    tokens: &ThemeTokens,
    is_close: bool,
    tooltip: &str,
    paint: fn(&egui::Painter, egui::Pos2, Color32),
) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(30.0, 26.0), Sense::click());
    let hovered = resp.hovered();

    let bg = if hovered {
        if is_close {
            Color32::from_rgb(0xD9, 0x45, 0x55)
        } else {
            tokens.bg_hover
        }
    } else {
        Color32::TRANSPARENT
    };

    let fg = if hovered && is_close {
        Color32::WHITE
    } else if hovered {
        tokens.text_primary
    } else {
        tokens.text_secondary
    };

    let painter = ui.painter_at(rect);
    if bg != Color32::TRANSPARENT {
        painter.rect_filled(rect, CornerRadius::same(5), bg);
    }
    paint(&painter, rect.center(), fg);

    resp.on_hover_text(tooltip).clicked()
}

/// Enables smooth native edge/corner resizing when running with `with_decorations(false)`.
fn handle_window_resize(ctx: &egui::Context, viewport_rect: Rect) {
    let is_maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
    if is_maximized {
        return;
    }

    let (hover_pos, primary_pressed, any_down) = ctx.input(|i| {
        (
            i.pointer.hover_pos(),
            i.pointer.primary_pressed(),
            i.pointer.any_down(),
        )
    });

    let Some(pos) = hover_pos else {
        return;
    };

    const EDGE: f32 = 5.0;
    let left = pos.x - viewport_rect.left() <= EDGE;
    let right = viewport_rect.right() - pos.x <= EDGE;
    let top = pos.y - viewport_rect.top() <= EDGE;
    let bottom = viewport_rect.bottom() - pos.y <= EDGE;

    let direction = match (left, right, top, bottom) {
        (true, _, true, _) => Some((ResizeDirection::NorthWest, CursorIcon::ResizeNwSe)),
        (_, true, true, _) => Some((ResizeDirection::NorthEast, CursorIcon::ResizeNeSw)),
        (true, _, _, true) => Some((ResizeDirection::SouthWest, CursorIcon::ResizeNeSw)),
        (_, true, _, true) => Some((ResizeDirection::SouthEast, CursorIcon::ResizeNwSe)),
        (true, _, _, _) => Some((ResizeDirection::West, CursorIcon::ResizeHorizontal)),
        (_, true, _, _) => Some((ResizeDirection::East, CursorIcon::ResizeHorizontal)),
        (_, _, true, _) => Some((ResizeDirection::North, CursorIcon::ResizeVertical)),
        (_, _, _, true) => Some((ResizeDirection::South, CursorIcon::ResizeVertical)),
        _ => None,
    };

    if let Some((dir, cursor)) = direction {
        if !any_down || primary_pressed {
            ctx.set_cursor_icon(cursor);
        }
        if primary_pressed {
            ctx.send_viewport_cmd(ViewportCommand::BeginResize(dir));
        }
    }
}

/// Decodes any image format supported by the `image` crate (PNG, JPEG, WebP, BMP, GIF, TIFF, PPM, etc.)
/// into a [`peniko::ImageData`] ready for Vello CPU/GPU rendering.
pub(crate) fn decode_image_bytes(bytes: &[u8]) -> Result<(u32, u32, ImageData), String> {
    let img = image::load_from_memory(bytes).map_err(|e| e.to_string())?;
    let w = img.width();
    let h = img.height();
    if w == 0 || h == 0 {
        return Err("image has zero dimensions".to_string());
    }
    Ok((w, h, image_data_from_dynamic_image(&img)))
}
