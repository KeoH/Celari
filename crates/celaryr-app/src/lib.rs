//! Celaryr App library exports for desktop UI, tests, and documentation screenshot capture.

pub mod align;
pub mod app;
pub mod clipboard;
pub mod coords;
pub mod document_dialog;
pub mod export_dialog;
pub mod i18n;
pub mod icons;
pub mod inspector;
pub mod path_actions;
pub mod recent_projects;
pub mod scene_panel;
pub mod shortcuts;
pub mod snap;
pub mod stage;
pub mod tablet;
pub mod theme;
pub mod timeline_ui;
pub mod tools;
pub mod welcome;

#[cfg(test)]
mod tests;
