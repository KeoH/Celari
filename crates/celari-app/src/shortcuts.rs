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

/// Grouping category for the searchable Shortcuts reference in Settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShortcutCategory {
    Tools,
    SelectionEdit,
    PathsSymbols,
    Timeline,
    ViewFile,
}

impl ShortcutCategory {
    pub const ALL: [Self; 5] = [
        Self::Tools,
        Self::SelectionEdit,
        Self::PathsSymbols,
        Self::Timeline,
        Self::ViewFile,
    ];

    pub const fn label_for(self, lang: Language) -> &'static str {
        match self {
            Self::Tools => lang.t("Tools", "Herramientas"),
            Self::SelectionEdit => lang.t("Selection & Edit", "Selección y Edición"),
            Self::PathsSymbols => lang.t("Paths & Symbols", "Trazos y Símbolos"),
            Self::Timeline => lang.t("Timeline", "Línea de Tiempo"),
            Self::ViewFile => lang.t("View & File", "Vista y Archivo"),
        }
    }
}

/// Single catalog entry for the Settings → Shortcuts reference table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShortcutEntry {
    pub category: ShortcutCategory,
    pub keys: &'static str,
    pub action_en: &'static str,
    pub action_es: &'static str,
}

impl ShortcutEntry {
    pub const fn action_for(&self, lang: Language) -> &'static str {
        match lang {
            Language::English => self.action_en,
            Language::Spanish => self.action_es,
        }
    }
}

/// Canonical keyboard shortcut catalog synchronized with [`resolve_key_shortcut`].
pub fn shortcuts_catalog() -> &'static [ShortcutEntry] {
    const ENTRIES: &[ShortcutEntry] = &[
        // Tools
        ShortcutEntry { category: ShortcutCategory::Tools, keys: "V", action_en: "Selection Tool", action_es: "Herramienta Selección" },
        ShortcutEntry { category: ShortcutCategory::Tools, keys: "A", action_en: "Subselection Tool (nodes)", action_es: "Subselección (nodos)" },
        ShortcutEntry { category: ShortcutCategory::Tools, keys: "Q", action_en: "Free Transform Tool", action_es: "Transformación Libre" },
        ShortcutEntry { category: ShortcutCategory::Tools, keys: "L", action_en: "Lasso Tool", action_es: "Herramienta Lazo" },
        ShortcutEntry { category: ShortcutCategory::Tools, keys: "P", action_en: "Pen Tool (Bézier)", action_es: "Pluma (Bézier)" },
        ShortcutEntry { category: ShortcutCategory::Tools, keys: "Y", action_en: "Pencil Tool", action_es: "Lápiz" },
        ShortcutEntry { category: ShortcutCategory::Tools, keys: "B", action_en: "Brush Tool", action_es: "Pincel" },
        ShortcutEntry { category: ShortcutCategory::Tools, keys: "N", action_en: "Line Tool", action_es: "Línea" },
        ShortcutEntry { category: ShortcutCategory::Tools, keys: "O", action_en: "Oval Tool", action_es: "Óvalo" },
        ShortcutEntry { category: ShortcutCategory::Tools, keys: "R", action_en: "Rectangle Tool", action_es: "Rectángulo" },
        ShortcutEntry { category: ShortcutCategory::Tools, keys: "G", action_en: "Polystar Tool", action_es: "PoliEstrella" },
        ShortcutEntry { category: ShortcutCategory::Tools, keys: "T", action_en: "Text Tool", action_es: "Texto" },
        ShortcutEntry { category: ShortcutCategory::Tools, keys: "K", action_en: "Paint Bucket", action_es: "Bote de Pintura" },
        ShortcutEntry { category: ShortcutCategory::Tools, keys: "S", action_en: "Ink Bottle (stroke)", action_es: "Bote de Tinta (trazo)" },
        ShortcutEntry { category: ShortcutCategory::Tools, keys: "I", action_en: "Eyedropper", action_es: "Cuentagotas" },
        ShortcutEntry { category: ShortcutCategory::Tools, keys: "F", action_en: "Gradient Transform", action_es: "Transformación de Degradado" },
        ShortcutEntry { category: ShortcutCategory::Tools, keys: "U", action_en: "Width Tool (stroke)", action_es: "Herramienta de Anchura" },
        ShortcutEntry { category: ShortcutCategory::Tools, keys: "E", action_en: "Eraser Tool", action_es: "Borrador" },
        ShortcutEntry { category: ShortcutCategory::Tools, keys: "J", action_en: "Toggle Merge / Object Drawing", action_es: "Alternar Dibujo Combinado / Objeto" },
        // Selection & Edit
        ShortcutEntry { category: ShortcutCategory::SelectionEdit, keys: "Ctrl+Z", action_en: "Undo", action_es: "Deshacer" },
        ShortcutEntry { category: ShortcutCategory::SelectionEdit, keys: "Ctrl+Shift+Z / Ctrl+Y", action_en: "Redo", action_es: "Rehacer" },
        ShortcutEntry { category: ShortcutCategory::SelectionEdit, keys: "Ctrl+C", action_en: "Copy selection", action_es: "Copiar selección" },
        ShortcutEntry { category: ShortcutCategory::SelectionEdit, keys: "Ctrl+X", action_en: "Cut selection", action_es: "Cortar selección" },
        ShortcutEntry { category: ShortcutCategory::SelectionEdit, keys: "Ctrl+V", action_en: "Paste", action_es: "Pegar" },
        ShortcutEntry { category: ShortcutCategory::SelectionEdit, keys: "Ctrl+Shift+V", action_en: "Paste in place", action_es: "Pegar in situ" },
        ShortcutEntry { category: ShortcutCategory::SelectionEdit, keys: "Ctrl+D", action_en: "Duplicate selection", action_es: "Duplicar selección" },
        ShortcutEntry { category: ShortcutCategory::SelectionEdit, keys: "Delete / Backspace", action_en: "Delete selection", action_es: "Eliminar selección" },
        ShortcutEntry { category: ShortcutCategory::SelectionEdit, keys: "Ctrl+G", action_en: "Group selection", action_es: "Agrupar selección" },
        ShortcutEntry { category: ShortcutCategory::SelectionEdit, keys: "Ctrl+Shift+G", action_en: "Ungroup selection", action_es: "Desagrupar selección" },
        ShortcutEntry { category: ShortcutCategory::SelectionEdit, keys: "Ctrl+Shift+↑", action_en: "Bring to front", action_es: "Traer al frente" },
        ShortcutEntry { category: ShortcutCategory::SelectionEdit, keys: "Ctrl+↑", action_en: "Bring forward", action_es: "Traer adelante" },
        ShortcutEntry { category: ShortcutCategory::SelectionEdit, keys: "Ctrl+↓", action_en: "Send backward", action_es: "Enviar atrás" },
        ShortcutEntry { category: ShortcutCategory::SelectionEdit, keys: "Ctrl+Shift+↓", action_en: "Send to back", action_es: "Enviar al fondo" },
        // Paths & Symbols
        ShortcutEntry { category: ShortcutCategory::PathsSymbols, keys: "F8", action_en: "Convert to Symbol", action_es: "Convertir en Símbolo" },
        ShortcutEntry { category: ShortcutCategory::PathsSymbols, keys: "Ctrl+B", action_en: "Break apart (symbol / text / group)", action_es: "Separar (símbolo / texto / grupo)" },
        ShortcutEntry { category: ShortcutCategory::PathsSymbols, keys: "Ctrl+Shift+J", action_en: "Join open paths", action_es: "Unir trazos abiertos" },
        // Timeline
        ShortcutEntry { category: ShortcutCategory::Timeline, keys: "Enter", action_en: "Play / Pause animation", action_es: "Reproducir / Pausar animación" },
        ShortcutEntry { category: ShortcutCategory::Timeline, keys: ",", action_en: "Previous frame", action_es: "Fotograma anterior" },
        ShortcutEntry { category: ShortcutCategory::Timeline, keys: ".", action_en: "Next frame", action_es: "Fotograma siguiente" },
        ShortcutEntry { category: ShortcutCategory::Timeline, keys: "F5", action_en: "Insert frame", action_es: "Insertar fotograma" },
        ShortcutEntry { category: ShortcutCategory::Timeline, keys: "Shift+F5", action_en: "Remove frame", action_es: "Quitar fotograma" },
        ShortcutEntry { category: ShortcutCategory::Timeline, keys: "F6", action_en: "Insert keyframe", action_es: "Insertar fotograma clave" },
        ShortcutEntry { category: ShortcutCategory::Timeline, keys: "F7", action_en: "Insert blank keyframe", action_es: "Insertar fotograma clave vacío" },
        ShortcutEntry { category: ShortcutCategory::Timeline, keys: "Alt+O", action_en: "Toggle Onion Skin", action_es: "Alternar Papel Cebolla" },
        // View & File
        ShortcutEntry { category: ShortcutCategory::ViewFile, keys: "Space + Drag", action_en: "Pan canvas", action_es: "Desplazar lienzo" },
        ShortcutEntry { category: ShortcutCategory::ViewFile, keys: "Shift+Space + Drag", action_en: "Rotate canvas view", action_es: "Rotar vista del lienzo" },
        ShortcutEntry { category: ShortcutCategory::ViewFile, keys: "Ctrl+Alt+G", action_en: "Toggle grid", action_es: "Mostrar / ocultar rejilla" },
        ShortcutEntry { category: ShortcutCategory::ViewFile, keys: "Ctrl+R", action_en: "Toggle rulers", action_es: "Mostrar / ocultar reglas" },
        ShortcutEntry { category: ShortcutCategory::ViewFile, keys: "Tab", action_en: "Toggle Focus Mode", action_es: "Alternar Modo Enfoque" },
        ShortcutEntry { category: ShortcutCategory::ViewFile, keys: "Shift+F2", action_en: "Toggle Scenes panel", action_es: "Mostrar panel Escenas" },
        ShortcutEntry { category: ShortcutCategory::ViewFile, keys: "Ctrl+N", action_en: "New project", action_es: "Nuevo proyecto" },
        ShortcutEntry { category: ShortcutCategory::ViewFile, keys: "Ctrl+O", action_en: "Open project", action_es: "Abrir proyecto" },
        ShortcutEntry { category: ShortcutCategory::ViewFile, keys: "Ctrl+S", action_en: "Save project", action_es: "Guardar proyecto" },
        ShortcutEntry { category: ShortcutCategory::ViewFile, keys: "Ctrl+J", action_en: "Document properties", action_es: "Propiedades del documento" },
    ];
    ENTRIES
}

/// Filters [`shortcuts_catalog`] by case-insensitive substring match against key, English, or Spanish action.
pub fn filter_shortcuts(query: &str, _lang: Language) -> Vec<&'static ShortcutEntry> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return shortcuts_catalog().iter().collect();
    }
    shortcuts_catalog()
        .iter()
        .filter(|entry| {
            entry.keys.to_ascii_lowercase().contains(&q)
                || entry.action_en.to_ascii_lowercase().contains(&q)
                || entry.action_es.to_ascii_lowercase().contains(&q)
        })
        .collect()
}
