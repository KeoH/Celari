//! Internationalization (i18n) and user preference persistence for Celari Studio.
//!
//! Default language is English (`Language::English`), with full Spanish (`Language::Spanish`)
//! localization configurable from the Settings menu and Preferences dialog.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Supported UI languages for Celari Studio.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    #[default]
    #[serde(alias = "en")]
    English,
    #[serde(alias = "es")]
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

/// Persisted desktop application preferences stored in the user's config directory.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct AppPreferences {
    #[serde(default)]
    pub language: Language,
}

/// Resolves the platform-appropriate Celari configuration directory.
pub fn config_dir() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .map(|dir| dir.join("celari"))
    }
    #[cfg(target_os = "macos")]
    {
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .map(|dir| {
                dir.join("Library")
                    .join("Application Support")
                    .join("celari")
            })
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
            return Some(PathBuf::from(xdg).join("celari"));
        }
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .map(|dir| dir.join(".config").join("celari"))
    }
}

/// Resolves the platform-appropriate path for `celari/preferences.json`.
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
            "Failed to save Celari preferences to {}: {err}",
            path.display()
        );
    }
}

/// Saves user preferences to an explicit file path, creating parent directories if needed.
pub fn save_preferences_to(path: &Path, prefs: &AppPreferences) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(prefs)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    std::fs::write(path, json)
}
