//! Internationalization (i18n) and user preference persistence for Celaryr Studio.
//!
//! Default language is English (`Language::English`), with full Spanish (`Language::Spanish`)
//! localization configurable from the Settings menu and Preferences dialog.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::tablet::PressureCurve;
use crate::theme::ThemeMode;

/// Supported UI languages for Celaryr Studio.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    #[default]
    #[serde(alias = "en", alias = "English")]
    English,
    #[serde(alias = "es", alias = "Spanish")]
    Spanish,
}

impl Language {
    /// All supported languages in display order.
    pub const ALL: [Self; 2] = [Self::English, Self::Spanish];

    /// ISO 639-1 language code.
    pub const fn code(self) -> &'static str {
        match self {
            Self::English => "en",
            Self::Spanish => "es",
        }
    }

    /// Parses a language code (`"en"`, `"es"`, `"english"`, `"spanish"`).
    pub fn from_code(code: &str) -> Option<Self> {
        match code.trim().to_ascii_lowercase().as_str() {
            "en" | "en-us" | "en-gb" | "english" => Some(Self::English),
            "es" | "es-es" | "es-mx" | "es-ar" | "spanish" | "español" => Some(Self::Spanish),
            _ => None,
        }
    }

    /// Native display name shown in language selectors.
    pub const fn native_name(self) -> &'static str {
        match self {
            Self::English => "English",
            Self::Spanish => "Español",
        }
    }

    /// Returns the localized string for the active language.
    #[inline]
    pub const fn t<'a>(self, en: &'a str, es: &'a str) -> &'a str {
        match self {
            Self::English => en,
            Self::Spanish => es,
        }
    }
}

/// Persisted open/closed state for the right Inspector accordions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct InspectorSectionsState {
    pub style: bool,
    pub transform: bool,
    pub align_order: bool,
    pub path_boolean: bool,
    pub segments: bool,
    pub pivot: bool,
}

impl Default for InspectorSectionsState {
    fn default() -> Self {
        Self {
            style: true,
            transform: true,
            align_order: false,
            path_boolean: false,
            segments: false,
            pivot: false,
        }
    }
}

/// Persisted desktop application preferences stored in the user's config directory.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppPreferences {
    // 1. General & Interface
    pub language: Language,
    pub theme_mode: ThemeMode,
    pub ui_scale: f32,
    pub inspector_width: f32,
    pub remember_panels: bool,
    pub show_toolbar: bool,
    pub show_timeline: bool,
    pub show_properties: bool,
    pub show_library: bool,
    pub undo_limit: usize,
    pub autosave_interval_secs: u64,
    pub default_projects_dir: Option<PathBuf>,

    // 2. Drawing & Tablet
    pub default_object_drawing: bool,
    pub tablet_curve: PressureCurve,
    pub tablet_min_pressure: f32,
    pub tablet_max_pressure: f32,
    pub tablet_use_tilt: bool,
    pub tablet_auto_eraser_tip: bool,
    pub default_pencil_smoothing: f64,
    pub default_pencil_auto_close: bool,
    pub default_pencil_close_dist: f64,
    pub default_brush_smoothing: f64,

    // 3. Stage & Snapping
    pub default_grid_size: f64,
    pub show_grid_on_start: bool,
    pub show_rulers_on_start: bool,
    pub snap_to_grid_on_start: bool,
    pub snap_to_guides_on_start: bool,
    pub snap_to_objects_on_start: bool,
    pub snap_to_stage_on_start: bool,
    pub snap_tolerance_px: f64,
    pub invert_zoom_wheel: bool,
    pub clip_to_stage_on_start: bool,

    // 4. Animation & Onion Skin
    pub default_new_width: u32,
    pub default_new_height: u32,
    pub default_new_fps_num: u32,
    pub default_new_fps_den: u32,
    pub onion_prev_frames: u32,
    pub onion_next_frames: u32,
    pub onion_base_opacity: f32,
    pub onion_outlines_only: bool,
    pub onion_prev_rgb: [u8; 3],
    pub onion_next_rgb: [u8; 3],

    // 5. Performance & Export
    pub prefer_gpu: bool,
    pub ffmpeg_path: Option<PathBuf>,
    pub default_export_format: String,
    pub default_export_transparent_png: bool,

    // 6. Inspector accordion states
    pub inspector_sections: InspectorSectionsState,
}

impl Default for AppPreferences {
    fn default() -> Self {
        Self {
            language: Language::default(),
            theme_mode: ThemeMode::default(),
            ui_scale: 1.0,
            inspector_width: 288.0,
            remember_panels: true,
            show_toolbar: true,
            show_timeline: true,
            show_properties: true,
            show_library: true,
            undo_limit: 200,
            autosave_interval_secs: 120,
            default_projects_dir: None,

            default_object_drawing: false,
            tablet_curve: PressureCurve::Linear,
            tablet_min_pressure: 0.05,
            tablet_max_pressure: 1.0,
            tablet_use_tilt: false,
            tablet_auto_eraser_tip: true,
            default_pencil_smoothing: 0.5,
            default_pencil_auto_close: true,
            default_pencil_close_dist: 18.0,
            default_brush_smoothing: 0.45,

            default_grid_size: 32.0,
            show_grid_on_start: false,
            show_rulers_on_start: false,
            snap_to_grid_on_start: false,
            snap_to_guides_on_start: true,
            snap_to_objects_on_start: true,
            snap_to_stage_on_start: true,
            snap_tolerance_px: 8.0,
            invert_zoom_wheel: false,
            clip_to_stage_on_start: false,

            default_new_width: 1920,
            default_new_height: 1080,
            default_new_fps_num: 24,
            default_new_fps_den: 1,
            onion_prev_frames: 2,
            onion_next_frames: 2,
            onion_base_opacity: 0.35,
            onion_outlines_only: false,
            onion_prev_rgb: [0xE0, 0x5A, 0x6D],
            onion_next_rgb: [0x34, 0xB3, 0x8A],

            prefer_gpu: true,
            ffmpeg_path: None,
            default_export_format: "mp4".to_string(),
            default_export_transparent_png: true,

            inspector_sections: InspectorSectionsState::default(),
        }
    }
}

/// Resolves the platform-appropriate Celaryr configuration directory.
pub fn config_dir() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .map(|dir| dir.join("celaryr"))
    }
    #[cfg(target_os = "macos")]
    {
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .map(|dir| {
                dir.join("Library")
                    .join("Application Support")
                    .join("celaryr")
            })
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
            return Some(PathBuf::from(xdg).join("celaryr"));
        }
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .map(|dir| dir.join(".config").join("celaryr"))
    }
}

/// Resolves the platform-appropriate path for `celaryr/preferences.json`.
pub fn preferences_path() -> Option<PathBuf> {
    config_dir().map(|dir| dir.join("preferences.json"))
}

/// Loads user preferences from the default config location, falling back to defaults.
pub fn load_preferences() -> AppPreferences {
    let Some(path) = preferences_path() else {
        return AppPreferences::default();
    };
    load_preferences_from(&path)
}

/// Loads user preferences from an explicit file path, falling back to defaults on any error.
pub fn load_preferences_from(path: &Path) -> AppPreferences {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return AppPreferences::default();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

/// Saves user preferences to the default config location.
pub fn save_preferences(prefs: &AppPreferences) {
    if let Some(path) = preferences_path()
        && let Err(err) = save_preferences_to(&path, prefs)
    {
        tracing::warn!(
            "Failed to save Celaryr preferences to {}: {err}",
            path.display()
        );
    }
}

/// Saves user preferences atomically to an explicit file path, creating parent directories if needed.
pub fn save_preferences_to(path: &Path, prefs: &AppPreferences) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(prefs)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    let tmp_path = path.with_extension("json.tmp");
    if std::fs::write(&tmp_path, &json).is_ok() {
        if std::fs::rename(&tmp_path, path).is_ok() {
            return Ok(());
        }
        let _ = std::fs::remove_file(&tmp_path);
    }
    std::fs::write(path, json)
}
