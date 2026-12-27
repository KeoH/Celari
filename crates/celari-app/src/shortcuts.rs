//! Flash-compatible keyboard shortcuts with Audit C-03 collision resolution.
//!
//! `Enter` is strictly assigned to Play/Pause while `Space` is reserved exclusively
//! for temporary Pan/Hand tool activation (`Space` + drag).

use egui::{Context, Key, Modifiers};

use crate::i18n::Language;

/// Active interactive tool in the left toolbar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ToolKind {
    #[default]
    Selection,
    Subselection,
    FreeTransform,
    Lasso,
    Pen,
    Pencil,
    Brush,
    Line,
    Oval,
    Rectangle,
    Polystar,
    Text,
    PaintBucket,
    InkBottle,
    Eyedropper,
    GradientTransform,
    WidthTool,
    Eraser,
}

impl ToolKind {
    pub const SELECTION_GROUP: [Self; 4] = [
        Self::Selection,
        Self::Subselection,
        Self::FreeTransform,
        Self::Lasso,
    ];

    pub const CREATION_GROUP: [Self; 14] = [
        Self::Pen,
        Self::Pencil,
        Self::Brush,
        Self::Line,
        Self::Oval,
        Self::Rectangle,
        Self::Polystar,
        Self::Text,
        Self::PaintBucket,
        Self::InkBottle,
        Self::Eyedropper,
        Self::GradientTransform,
        Self::WidthTool,
        Self::Eraser,
    ];

    pub fn label(self) -> &'static str {
        self.label_for(Language::English)
    }

    pub fn label_for(self, lang: Language) -> &'static str {
        match self {
            Self::Selection => lang.t("Selection", "Selección"),
            Self::Subselection => lang.t("Subselection", "Subselección"),
            Self::FreeTransform => lang.t("Free Transform", "Transformación Libre"),
            Self::Lasso => lang.t("Lasso", "Lazo"),
            Self::Pen => lang.t("Pen", "Pluma"),
            Self::Pencil => lang.t("Pencil", "Lápiz"),
            Self::Brush => lang.t("Brush", "Pincel"),
            Self::Line => lang.t("Line", "Línea"),
            Self::Oval => lang.t("Oval", "Óvalo"),
            Self::Rectangle => lang.t("Rectangle", "Rectángulo"),
            Self::Polystar => lang.t("Polystar", "PoliEstrella"),
            Self::Text => lang.t("Text", "Texto"),
            Self::PaintBucket => lang.t("Paint Bucket", "Bote de Pintura"),
            Self::InkBottle => lang.t("Ink Bottle", "Bote de Tinta"),
            Self::Eyedropper => lang.t("Eyedropper", "Cuentagotas"),
            Self::GradientTransform => {
                lang.t("Gradient Transform", "Transformación de Degradado")
            }
            Self::WidthTool => lang.t("Width Tool", "Herramienta de Anchura"),
            Self::Eraser => lang.t("Eraser", "Borrador"),
        }
    }

    pub fn shortcut_key(self) -> &'static str {
        match self {
            Self::Selection => "V",
            Self::Subselection => "A",
            Self::FreeTransform => "Q",
            Self::Lasso => "L",
            Self::Pen => "P",
            Self::Pencil => "Y",
            Self::Brush => "B",
            Self::Line => "N",
            Self::Oval => "O",
            Self::Rectangle => "R",
            Self::Polystar => "G",
            Self::Text => "T",
            Self::PaintBucket => "K",
            Self::InkBottle => "S",
            Self::Eyedropper => "I",
            Self::GradientTransform => "F",
            Self::WidthTool => "U",
            Self::Eraser => "E",
        }
    }

    pub fn tooltip(self) -> String {
        self.tooltip_for(Language::English)
    }

    pub fn tooltip_for(self, lang: Language) -> String {
        format!("{} ({})", self.label_for(lang), self.shortcut_key())
    }
}

/// High-level editor action dispatched by keyboard shortcuts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShortcutAction {
    SelectTool(ToolKind),
    PlayPause,
    PrevFrame,
    NextFrame,
    InsertFrame,
    RemoveFrame,
    InsertKeyframe,
    InsertBlankKeyframe,
    ConvertToSymbol,
    DuplicateSelection,
    CopySelection,
    CutSelection,
    Paste,
    PasteInPlace,
    GroupSelection,
    UngroupSelection,
    BreakApartSymbol,
    ToggleObjectDrawing,
    JoinPaths,
    BringToFront,
    BringForward,
    SendBackward,
    SendToBack,
    ToggleOnionSkin,
    ToggleGrid,
    ToggleRulers,
    ToggleFocusMode,
    Undo,
    Redo,
    SaveProject,
    OpenProject,
    NewProject,
    DocumentSettings,
    ToggleScenesPanel,
    DeleteSelection,
}

/// Pure key-to-action resolver following Audit C-03 (never binds `Space` to Play/Pause).
pub fn resolve_key_shortcut(
    key: Key,
    modifiers: Modifiers,
    text_editing: bool,
) -> Option<ShortcutAction> {
    let cmd = modifiers.command || modifiers.ctrl;

    // Ctrl+Alt+G toggles the Stage grid.
    if cmd && modifiers.alt && !text_editing && key == Key::G {
        return Some(ShortcutAction::ToggleGrid);
    }

    // File & history shortcuts work even while a text field isn't focused (and Ctrl+Z etc. when not editing text).
    if cmd && !modifiers.alt {
        match key {
            Key::Z if modifiers.shift => return Some(ShortcutAction::Redo),
            Key::Z => return Some(ShortcutAction::Undo),
            Key::Y => return Some(ShortcutAction::Redo),
            Key::S => return Some(ShortcutAction::SaveProject),
            Key::O => return Some(ShortcutAction::OpenProject),
            Key::N => return Some(ShortcutAction::NewProject),
            Key::R if !text_editing => return Some(ShortcutAction::ToggleRulers),
            Key::G if modifiers.shift => {
                return (!text_editing).then_some(ShortcutAction::UngroupSelection);
            }
            Key::G => return (!text_editing).then_some(ShortcutAction::GroupSelection),
            Key::C if !text_editing => return Some(ShortcutAction::CopySelection),
            Key::X if !text_editing => return Some(ShortcutAction::CutSelection),
            Key::V if !text_editing && modifiers.shift => {
                return Some(ShortcutAction::PasteInPlace);
            }
            Key::V if !text_editing => return Some(ShortcutAction::Paste),
            Key::J if modifiers.shift => {
                return (!text_editing).then_some(ShortcutAction::JoinPaths);
            }
            Key::J => return Some(ShortcutAction::DocumentSettings),
            Key::D if !text_editing => return Some(ShortcutAction::DuplicateSelection),
            Key::B if !text_editing => return Some(ShortcutAction::BreakApartSymbol),
            Key::ArrowUp if !text_editing && modifiers.shift => {
                return Some(ShortcutAction::BringToFront);
            }
            Key::ArrowUp if !text_editing => return Some(ShortcutAction::BringForward),
            Key::ArrowDown if !text_editing && modifiers.shift => {
                return Some(ShortcutAction::SendToBack);
            }
            Key::ArrowDown if !text_editing => return Some(ShortcutAction::SendBackward),
            _ => {}
        }
    }

    if text_editing {
        return None;
    }

    if modifiers.alt && !cmd && key == Key::O {
        return Some(ShortcutAction::ToggleOnionSkin);
    }

    if !cmd && !modifiers.alt {
        match key {
            Key::F2 if modifiers.shift => return Some(ShortcutAction::ToggleScenesPanel),
            Key::F5 if modifiers.shift => return Some(ShortcutAction::RemoveFrame),
            Key::F5 => return Some(ShortcutAction::InsertFrame),
            Key::F6 => return Some(ShortcutAction::InsertKeyframe),
            Key::F7 => return Some(ShortcutAction::InsertBlankKeyframe),
            Key::F8 => return Some(ShortcutAction::ConvertToSymbol),
            Key::Enter => return Some(ShortcutAction::PlayPause),
            Key::Comma => return Some(ShortcutAction::PrevFrame),
            Key::Period => return Some(ShortcutAction::NextFrame),
            Key::Tab => return Some(ShortcutAction::ToggleFocusMode),
            Key::Delete | Key::Backspace => return Some(ShortcutAction::DeleteSelection),
            Key::V => return Some(ShortcutAction::SelectTool(ToolKind::Selection)),
            Key::A => return Some(ShortcutAction::SelectTool(ToolKind::Subselection)),
            Key::Q => return Some(ShortcutAction::SelectTool(ToolKind::FreeTransform)),
            Key::L => return Some(ShortcutAction::SelectTool(ToolKind::Lasso)),
            Key::P => return Some(ShortcutAction::SelectTool(ToolKind::Pen)),
            Key::Y => return Some(ShortcutAction::SelectTool(ToolKind::Pencil)),
            Key::B => return Some(ShortcutAction::SelectTool(ToolKind::Brush)),
            Key::N => return Some(ShortcutAction::SelectTool(ToolKind::Line)),
            Key::O => return Some(ShortcutAction::SelectTool(ToolKind::Oval)),
            Key::R => return Some(ShortcutAction::SelectTool(ToolKind::Rectangle)),
            Key::G => return Some(ShortcutAction::SelectTool(ToolKind::Polystar)),
            Key::J => return Some(ShortcutAction::ToggleObjectDrawing),
            Key::T => return Some(ShortcutAction::SelectTool(ToolKind::Text)),
            Key::K => return Some(ShortcutAction::SelectTool(ToolKind::PaintBucket)),
            Key::S => return Some(ShortcutAction::SelectTool(ToolKind::InkBottle)),
            Key::I => return Some(ShortcutAction::SelectTool(ToolKind::Eyedropper)),
            Key::F => return Some(ShortcutAction::SelectTool(ToolKind::GradientTransform)),
            Key::U => return Some(ShortcutAction::SelectTool(ToolKind::WidthTool)),
            Key::E => return Some(ShortcutAction::SelectTool(ToolKind::Eraser)),
            // Audit C-03: Space is strictly reserved for Pan/Hand, NEVER Play/Pause.
            Key::Space => return None,
            _ => {}
        }
    }

    None
}

/// Collects triggered shortcut actions for the current frame and reports whether `Space` Pan is held.
pub fn collect_frame_shortcuts(ctx: &Context) -> (Vec<ShortcutAction>, bool) {
    let text_editing = ctx.egui_wants_keyboard_input();
    ctx.input(|input| {
        let space_pan = !text_editing && input.key_down(Key::Space);
        let mut actions = Vec::new();
        for event in &input.events {
            if let egui::Event::Key {
                key,
                pressed: true,
                repeat,
                modifiers,
                ..
            } = event
            {
                // Allow key repeat for frame stepping (, / .), undo/redo, and z-order stepping.
                let allow_repeat = matches!(
                    key,
                    Key::Comma | Key::Period | Key::Z | Key::Y | Key::ArrowUp | Key::ArrowDown
                );
                if *repeat && !allow_repeat {
                    continue;
                }
                if let Some(action) = resolve_key_shortcut(*key, *modifiers, text_editing) {
                    actions.push(action);
                }
            }
        }
        (actions, space_pan)
    })
}
