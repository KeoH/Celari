//! Structured clipboard for copying, cutting, pasting, and pasting-in-place
//! `DisplayElement`s across frames, layers, and scenes.

use celaryr_model::elements::DisplayElement;
use celaryr_model::ids::{ElementId, LayerId, SceneId};
use serde::{Deserialize, Serialize};

/// Serializable clipboard payload storing copied display elements and their origin metadata.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClipboardPayload {
    pub elements: Vec<DisplayElement>,
    pub source_scene_id: Option<SceneId>,
    pub source_layer_id: Option<LayerId>,
    pub source_frame: Option<u32>,
}

/// In-memory structured element clipboard with JSON serialization support and cascading paste offsets.
#[derive(Debug, Clone, Default)]
pub struct ElementClipboard {
    payload: Option<ClipboardPayload>,
    paste_serial: u32,
}

impl ElementClipboard {
    pub fn new() -> Self {
        Self::default()
    }

    /// Stores a copy of `elements` captured from `(scene_id, layer_id, frame)`.
    pub fn copy(
        &mut self,
        elements: Vec<DisplayElement>,
        scene_id: SceneId,
        layer_id: LayerId,
        frame: u32,
    ) {
        if elements.is_empty() {
            return;
        }
        self.payload = Some(ClipboardPayload {
            elements,
            source_scene_id: Some(scene_id),
            source_layer_id: Some(layer_id),
            source_frame: Some(frame),
        });
        self.paste_serial = 0;
    }

    pub fn has_content(&self) -> bool {
        self.payload
            .as_ref()
            .is_some_and(|p| !p.elements.is_empty())
    }

    pub fn payload(&self) -> Option<&ClipboardPayload> {
        self.payload.as_ref()
    }

    /// Serializes the current clipboard payload to JSON.
    pub fn to_json(&self) -> Option<String> {
        self.payload
            .as_ref()
            .and_then(|p| serde_json::to_string(p).ok())
    }

    /// Loads a clipboard payload from JSON, returning `true` on success.
    pub fn load_from_json(&mut self, json: &str) -> bool {
        if let Ok(payload) = serde_json::from_str::<ClipboardPayload>(json)
            && !payload.elements.is_empty()
        {
            self.payload = Some(payload);
            self.paste_serial = 0;
            true
        } else {
            false
        }
    }

    /// Clones copied elements with fresh `ElementId`s (and nested `VectorShape.id`s).
    ///
    /// - When `in_place` is `true`, preserves exact original coordinates.
    /// - When `in_place` is `false`, cascades by `(24, 24) * paste_serial` when pasting onto the
    ///   same `(scene, layer, frame)` (or on repeated pastes to a different location).
    pub fn prepare_paste(
        &mut self,
        in_place: bool,
        target_scene: SceneId,
        target_layer: LayerId,
        target_frame: u32,
    ) -> Vec<DisplayElement> {
        let Some(ref payload) = self.payload else {
            return Vec::new();
        };
        if payload.elements.is_empty() {
            return Vec::new();
        }

        let offset = if in_place {
            0.0
        } else {
            let same_origin = payload.source_scene_id == Some(target_scene)
                && payload.source_layer_id == Some(target_layer)
                && payload.source_frame == Some(target_frame);
            if same_origin || self.paste_serial > 0 {
                self.paste_serial = self.paste_serial.saturating_add(1);
                f64::from(self.paste_serial) * 24.0
            } else {
                // First paste into a different frame/layer/scene lands at exact position,
                // while subsequent pastes cascade cleanly.
                self.paste_serial = 1;
                0.0
            }
        };

        payload
            .elements
            .iter()
            .map(|el| clone_element_with_fresh_ids(el, offset))
            .collect()
    }
}

fn clone_element_with_fresh_ids(el: &DisplayElement, offset: f64) -> DisplayElement {
    let mut cloned = el.clone();
    match &mut cloned {
        DisplayElement::VectorObject(g) => {
            g.id = ElementId::new();
            for s in &mut g.shapes {
                s.id = ElementId::new();
            }
            g.transform.x += offset;
            g.transform.y += offset;
        }
        DisplayElement::PlanarCanvas(p) => {
            p.id = ElementId::new();
            for f in &mut p.faces {
                f.id = ElementId::new();
            }
            for e in &mut p.edges {
                e.id = ElementId::new();
            }
        }
        DisplayElement::SymbolInstance(si) => {
            si.id = ElementId::new();
            si.transform.x += offset;
            si.transform.y += offset;
        }
        DisplayElement::BitmapInstance(bi) => {
            bi.id = ElementId::new();
            bi.transform.x += offset;
            bi.transform.y += offset;
        }
        DisplayElement::Text(t) => {
            t.id = ElementId::new();
            t.transform.x += offset;
            t.transform.y += offset;
        }
    }
    cloned
}
