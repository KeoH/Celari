//! Recent projects persistence and display formatting for Celaryr Studio.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use celaryr_model::project::Project;
use serde::{Deserialize, Serialize};

use crate::i18n::config_dir;

/// Maximum number of recent project entries retained on disk.
pub const MAX_RECENT_PROJECTS: usize = 25;

/// Default number of recent projects visible on the Welcome screen before clicking "More…".
pub const DEFAULT_VISIBLE_RECENTS: usize = 10;

/// Metadata snapshot of a recently opened or saved `.clr` project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecentProjectEntry {
    pub path: PathBuf,
    pub title: String,
    pub width: u32,
    pub height: u32,
    pub fps_num: u32,
    pub fps_den: u32,
    pub scene_count: usize,
    pub last_opened_at: u64,
}

/// Manages the ordered list of recent projects with optional JSON persistence.
#[derive(Debug, Clone, Default)]
pub struct RecentProjectsStore {
    entries: Vec<RecentProjectEntry>,
    storage_path: Option<PathBuf>,
}

impl RecentProjectsStore {
    /// Creates an in-memory store with no disk persistence (used in headless mode & tests).
    pub fn new_in_memory() -> Self {
        Self {
            entries: Vec::new(),
            storage_path: None,
        }
    }

    /// Loads recent projects from the default platform config directory.
    pub fn load_default() -> Self {
        match recent_projects_path() {
            Some(path) => Self::load_from(path),
            None => Self::new_in_memory(),
        }
    }

    /// Loads recent projects from an explicit JSON file path.
    ///
    /// Missing or corrupt files gracefully yield an empty list backed by `path`.
    pub fn load_from(path: PathBuf) -> Self {
        let mut entries: Vec<RecentProjectEntry> = std::fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default();
        entries.sort_by(|a, b| b.last_opened_at.cmp(&a.last_opened_at));
        entries.truncate(MAX_RECENT_PROJECTS);
        Self {
            entries,
            storage_path: Some(path),
        }
    }

    /// Returns all tracked recent entries ordered from most recent to oldest.
    pub fn entries(&self) -> &[RecentProjectEntry] {
        &self.entries
    }

    /// Records a project opened from or saved to `path`, moving it to the top of the list.
    pub fn record_project(&mut self, path: &Path, project: &Project) {
        self.record_project_at(path, project, unix_now_secs());
    }

    /// Records a project with an explicit timestamp (useful for deterministic ordering in tests).
    pub fn record_project_at(&mut self, path: &Path, project: &Project, timestamp: u64) {
        let normalized = normalize_path(path);
        let title_trimmed = project.metadata.title.trim();
        let title = if !title_trimmed.is_empty() {
            title_trimmed.to_string()
        } else {
            normalized
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "Untitled".to_string())
        };

        let entry = RecentProjectEntry {
            path: normalized.clone(),
            title,
            width: project.settings.width,
            height: project.settings.height,
            fps_num: project.settings.fps.num,
            fps_den: project.settings.fps.den,
            scene_count: project.scenes.len().max(1),
            last_opened_at: timestamp,
        };

        self.entries
            .retain(|existing| !paths_match(&existing.path, path) && !paths_match(&existing.path, &normalized));
        self.entries.insert(0, entry);
        self.entries.sort_by(|a, b| b.last_opened_at.cmp(&a.last_opened_at));
        self.entries.truncate(MAX_RECENT_PROJECTS);
        self.save();
    }

    /// Removes the entry matching `path`, if present, and persists the updated list.
    pub fn remove_by_path(&mut self, path: &Path) {
        let normalized = normalize_path(path);
        let before = self.entries.len();
        self.entries
            .retain(|e| !paths_match(&e.path, path) && !paths_match(&e.path, &normalized));
        if self.entries.len() != before {
            self.save();
        }
    }

    /// Clears all recent project entries and persists the empty list.
    pub fn clear(&mut self) {
        if !self.entries.is_empty() {
            self.entries.clear();
            self.save();
        }
    }

    fn save(&self) {
        let Some(path) = &self.storage_path else {
            return;
        };
        if let Some(parent) = path.parent()
            && let Err(err) = std::fs::create_dir_all(parent)
        {
            tracing::warn!(
                "Failed to create Celaryr config directory {}: {err}",
                parent.display()
            );
            return;
        }
        match serde_json::to_string_pretty(&self.entries) {
            Ok(json) => {
                if let Err(err) = std::fs::write(path, json) {
                    tracing::warn!(
                        "Failed to save recent projects to {}: {err}",
                        path.display()
                    );
                }
            }
            Err(err) => {
                tracing::warn!("Failed to serialize recent projects: {err}");
            }
        }
    }
}

/// Resolves the platform-appropriate path for `celaryr/recent_projects.json`.
pub fn recent_projects_path() -> Option<PathBuf> {
    config_dir().map(|dir| dir.join("recent_projects.json"))
}

/// Formats a project's parent directory path for compact display (replacing home dir with `~`).
pub fn format_recent_directory(path: &Path) -> String {
    let env_home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(|h| h.to_string_lossy().into_owned());
    format_recent_directory_with_home(path, env_home.as_deref())
}

/// Formats a project's parent directory path using an explicit optional home directory.
pub fn format_recent_directory_with_home(path: &Path, home_dir: Option<&str>) -> String {
    let raw = path.to_string_lossy().replace('\\', "/");
    let Some(last_slash) = raw.rfind('/') else {
        return String::new();
    };
    let mut dir = if last_slash > 0 {
        raw[..last_slash].to_string()
    } else {
        "/".to_string()
    };

    if dir.is_empty() {
        return String::new();
    }

    if let Some(home) = home_dir {
        let clean_home = home.replace('\\', "/");
        let clean_home = clean_home.trim_end_matches('/');
        if !clean_home.is_empty() {
            if dir == clean_home {
                return "~".to_string();
            }
            if let Some(rest) = dir.strip_prefix(clean_home)
                && rest.starts_with('/')
            {
                dir = format!("~{rest}");
                return dir;
            }
        }
    }

    // Fallback heuristic for POSIX `/home/<user>` or `/Users/<user>`
    for prefix in ["/home/", "/Users/"] {
        if let Some(after_prefix) = dir.strip_prefix(prefix) {
            if let Some(slash_idx) = after_prefix.find('/') {
                let rest = &after_prefix[slash_idx..];
                return format!("~{rest}");
            } else if !after_prefix.is_empty() {
                return "~".to_string();
            }
        }
    }

    dir
}

/// Formats a rational FPS compactly (`"24 fps"`, `"23.98 fps"`, `"29.97 fps"`).
pub fn format_fps_compact(num: u32, den: u32) -> String {
    if num == 0 || den == 0 {
        return "— fps".to_string();
    }
    let fps = f64::from(num) / f64::from(den);
    let rounded = fps.round();
    if (fps - rounded).abs() < 0.005 {
        format!("{rounded:.0} fps")
    } else {
        format!("{fps:.2} fps")
    }
}

fn normalize_path(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn paths_match(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => false,
    }
}

fn unix_now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}
