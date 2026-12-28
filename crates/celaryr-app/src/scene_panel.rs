//! Flash-style Scene Manager panel (`Shift+F2`) and compact Scene Edit Bar.
//!
//! Supports switching, adding, duplicating, renaming, reordering, and deleting scenes
//! through undoable `celaryr-model` commands.

use celaryr_model::project::Project;
use egui::{Color32, CornerRadius, RichText, Stroke, Ui, vec2};

use crate::i18n::Language;
use crate::theme::ThemeTokens;

/// Action emitted by [`ScenePanel`] or the Scene Edit Bar for `CelaryrApp` to execute.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScenePanelAction {
    SelectScene(usize),
    AddScene,
    DuplicateScene(usize),
    DeleteScene(usize),
    RenameScene { index: usize, new_name: String },
    ReorderScene { from: usize, to: usize },
}

/// Interactive state for the floating Flash-style Scene Manager (`Shift+F2`).
#[derive(Debug, Default)]
pub struct ScenePanel {
    pub open: bool,
    renaming_idx: Option<usize>,
    rename_buf: String,
}

impl ScenePanel {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn toggle(&mut self) {
        self.open = !self.open;
        if !self.open {
            self.renaming_idx = None;
        }
    }

    /// Renders the floating `Escenas` panel (`Shift+F2`) and returns an optional action.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        tokens: &ThemeTokens,
        lang: Language,
        project: &Project,
        active_scene_idx: usize,
    ) -> Option<ScenePanelAction> {
        if !self.open {
            return None;
        }

        let mut open = self.open;
        let mut action: Option<ScenePanelAction> = None;
        let scene_count = project.scenes.len();
        let fps = project.settings.fps.as_f64().max(1.0);

        egui::Window::new(lang.t("Scenes", "Escenas"))
            .id(egui::Id::NULL.with("celaryr_scenes_window"))
            .open(&mut open)
            .collapsible(true)
            .resizable(true)
            .default_width(300.0)
            .default_height(280.0)
            .min_width(250.0)
            .show(ctx, |ui| {
                ui.label(
                    RichText::new(lang.t(
                        "Top-to-bottom order defines the scene sequence. All scenes share the same Library.",
                        "El orden de arriba a abajo define la secuencia de escenas. Todas comparten la misma Biblioteca.",
                    ))
                    .size(11.0)
                    .color(tokens.text_secondary),
                );
                ui.add_space(6.0);

                egui::ScrollArea::vertical()
                    .max_height(220.0)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for (idx, scene) in project.scenes.iter().enumerate() {
                            let is_active = idx == active_scene_idx;
                            let frames = scene.timeline.total_frames().max(1);
                            let secs = f64::from(frames) / fps;

                            let row_fill = if is_active {
                                tokens.accent.linear_multiply(0.22)
                            } else {
                                tokens.bg_elevated
                            };
                            let row_stroke = if is_active {
                                Stroke::new(1.0, tokens.accent)
                            } else {
                                Stroke::new(1.0, tokens.divider_color())
                            };

                            egui::Frame::NONE
                                .fill(row_fill)
                                .stroke(row_stroke)
                                .corner_radius(CornerRadius::same(4))
                                .inner_margin(egui::Margin::symmetric(8, 5))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(format!("{}.", idx + 1))
                                                .monospace()
                                                .size(11.0)
                                                .color(tokens.text_muted),
                                        );

                                        if self.renaming_idx == Some(idx) {
                                            let te = ui.add(
                                                egui::TextEdit::singleline(&mut self.rename_buf)
                                                    .desired_width(130.0),
                                            );
                                            let enter = te.lost_focus()
                                                && ui.input(|i| i.key_pressed(egui::Key::Enter));
                                            if enter || ui.small_button("OK").clicked() {
                                                let trimmed = self.rename_buf.trim().to_string();
                                                if !trimmed.is_empty() && trimmed != scene.name {
                                                    action = Some(ScenePanelAction::RenameScene {
                                                        index: idx,
                                                        new_name: trimmed,
                                                    });
                                                }
                                                self.renaming_idx = None;
                                            }
                                            if ui.small_button("✕").clicked() {
                                                self.renaming_idx = None;
                                            }
                                        } else {
                                            let name_resp = ui.selectable_label(
                                                is_active,
                                                RichText::new(&scene.name)
                                                    .strong()
                                                    .size(12.0)
                                                    .color(if is_active {
                                                        Color32::WHITE
                                                    } else {
                                                        tokens.text_primary
                                                    }),
                                            );
                                            if name_resp.clicked() && !is_active {
                                                action = Some(ScenePanelAction::SelectScene(idx));
                                            }
                                            if name_resp.double_clicked() {
                                                self.renaming_idx = Some(idx);
                                                self.rename_buf = scene.name.clone();
                                            }
                                        }

                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                ui.spacing_mut().item_spacing.x = 3.0;

                                                // Move down
                                                if ui
                                                    .add_enabled(
                                                        idx + 1 < scene_count,
                                                        egui::Button::new("↓").small(),
                                                    )
                                                    .on_hover_text(lang.t("Move scene down", "Mover escena abajo"))
                                                    .clicked()
                                                {
                                                    action = Some(ScenePanelAction::ReorderScene {
                                                        from: idx,
                                                        to: idx + 1,
                                                    });
                                                }
                                                // Move up
                                                if ui
                                                    .add_enabled(
                                                        idx > 0,
                                                        egui::Button::new("↑").small(),
                                                    )
                                                    .on_hover_text(lang.t("Move scene up", "Mover escena arriba"))
                                                    .clicked()
                                                {
                                                    action = Some(ScenePanelAction::ReorderScene {
                                                        from: idx,
                                                        to: idx - 1,
                                                    });
                                                }
                                                // Rename
                                                if ui
                                                    .small_button("✎")
                                                    .on_hover_text(lang.t("Rename scene", "Renombrar escena"))
                                                    .clicked()
                                                {
                                                    self.renaming_idx = Some(idx);
                                                    self.rename_buf = scene.name.clone();
                                                }

                                                ui.label(
                                                    RichText::new(format!("{frames}f · {secs:.1}s"))
                                                        .monospace()
                                                        .size(10.0)
                                                        .color(tokens.text_muted),
                                                );
                                            },
                                        );
                                    });
                                });
                            ui.add_space(3.0);
                        }
                    });

                ui.add_space(6.0);
                ui.separator();
                ui.add_space(4.0);

                ui.horizontal(|ui| {
                    if ui
                        .button(lang.t("+ New", "+ Nueva"))
                        .on_hover_text(lang.t("Add a new scene to the project", "Añadir una nueva escena al proyecto"))
                        .clicked()
                    {
                        action = Some(ScenePanelAction::AddScene);
                    }
                    if ui
                        .button(lang.t("Duplicate", "Duplicar"))
                        .on_hover_text(lang.t("Duplicate the active scene", "Duplicar la escena activa"))
                        .clicked()
                    {
                        action = Some(ScenePanelAction::DuplicateScene(active_scene_idx));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add_enabled(scene_count > 1, egui::Button::new(lang.t("Delete", "Eliminar")))
                            .on_hover_text(lang.t("Delete the active scene (requires at least 2 scenes)", "Eliminar la escena activa (requiere al menos 2 escenas)"))
                            .clicked()
                        {
                            action = Some(ScenePanelAction::DeleteScene(active_scene_idx));
                        }
                    });
                });
            });

        self.open &= open;
        action
    }

    /// Compact Flash-style Scene Edit Bar selector (suitable for top bar / stage header).
    pub fn show_compact_selector(
        &mut self,
        ui: &mut Ui,
        tokens: &ThemeTokens,
        lang: Language,
        project: &Project,
        active_scene_idx: usize,
    ) -> Option<ScenePanelAction> {
        let mut action: Option<ScenePanelAction> = None;
        let current_name = project
            .scenes
            .get(active_scene_idx)
            .map(|s| s.name.as_str())
            .unwrap_or_else(|| lang.t("Scene 1", "Escena 1"));

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let badge = format!(
                "{current_name} ({}/{})",
                active_scene_idx + 1,
                project.scenes.len().max(1)
            );
            egui::ComboBox::from_id_salt("celaryr_scene_edit_bar_combo")
                .selected_text(
                    RichText::new(badge)
                        .size(11.5)
                        .color(tokens.text_primary),
                )
                .width(136.0)
                .show_ui(ui, |ui| {
                    for (idx, scene) in project.scenes.iter().enumerate() {
                        if ui
                            .selectable_label(idx == active_scene_idx, format!("{}. {}", idx + 1, scene.name))
                            .clicked()
                            && idx != active_scene_idx
                        {
                            action = Some(ScenePanelAction::SelectScene(idx));
                        }
                    }
                    ui.separator();
                    if ui.button(lang.t("+ New scene", "+ Nueva escena")).clicked() {
                        action = Some(ScenePanelAction::AddScene);
                    }
                    if ui.button(lang.t("Manage scenes... (Shift+F2)", "Gestionar escenas... (Shift+F2)")).clicked() {
                        self.open = true;
                    }
                });

            if ui
                .add(
                    egui::Button::new(RichText::new("+").size(12.0))
                        .min_size(vec2(22.0, 22.0)),
                )
                .on_hover_text(lang.t("Add new scene", "Añadir nueva escena"))
                .clicked()
            {
                action = Some(ScenePanelAction::AddScene);
            }
        });

        action
    }
}
