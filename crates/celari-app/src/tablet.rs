//! Tablet/stylus pressure, tilt, and eraser-tip input abstraction.
//!
//! Reads pressure from `egui::Event::Touch { force, .. }` (and `multi_touch()` fallback)
//! and accepts injected native stylus samples via [`TabletInputState::feed_external_stylus`].
//! Falls back smoothly to mouse velocity pressure when configured.

use serde::{Deserialize, Serialize};

/// Pressure response curve applied to normalized stylus pressure in `0.0..=1.0`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum PressureCurve {
    Soft,
    #[default]
    Linear,
    Firm,
}

impl PressureCurve {
    pub fn apply(self, raw: f64) -> f64 {
        let p = if raw.is_finite() {
            raw.clamp(0.0, 1.0)
        } else {
            0.5
        };
        match self {
            Self::Soft => p.powf(0.65),
            Self::Linear => p,
            Self::Firm => p.powf(1.55),
        }
    }
}

/// Hardware stylus sample that can be fed from platform-native tablet APIs or tests.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct StylusSample {
    pub pressure: Option<f64>,
    pub tilt_x: f64,
    pub tilt_y: f64,
    pub is_eraser_tip: bool,
}

/// User-configurable pressure and stylus preferences.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TabletSettings {
    pub use_pressure: bool,
    pub pressure_curve: PressureCurve,
    pub mouse_velocity_pressure: bool,
    pub use_tilt: bool,
    pub min_pressure: f32,
    pub max_pressure: f32,
    pub auto_eraser_tip: bool,
}

impl Default for TabletSettings {
    fn default() -> Self {
        Self {
            use_pressure: true,
            pressure_curve: PressureCurve::Linear,
            mouse_velocity_pressure: true,
            use_tilt: false,
            min_pressure: 0.05,
            max_pressure: 1.0,
            auto_eraser_tip: true,
        }
    }
}

/// Tracks the latest stylus/touch force, tilt, and eraser-tip state across frames.
#[derive(Debug, Clone, Default)]
pub struct TabletInputState {
    latest_force: Option<f64>,
    latest_tilt: (f64, f64),
    active_hardware_stylus: bool,
    eraser_tip_active: bool,
}

impl TabletInputState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Reads touch/stylus pressure events from `egui::Context` for the current frame.
    pub fn update_from_egui(&mut self, ctx: &egui::Context) {
        let (events, mt_force) = ctx.input(|i| (i.events.clone(), i.multi_touch().map(|m| m.force)));
        let mut saw_touch = false;
        for ev in events {
            if let egui::Event::Touch { phase, force, .. } = ev {
                saw_touch = true;
                match phase {
                    egui::TouchPhase::Start | egui::TouchPhase::Move => {
                        if let Some(f) = force
                            && f.is_finite()
                            && f > 0.0
                        {
                            self.latest_force = Some(f64::from(f).clamp(0.0, 1.0));
                            self.active_hardware_stylus = true;
                        }
                    }
                    egui::TouchPhase::End | egui::TouchPhase::Cancel => {
                        self.latest_force = None;
                    }
                }
            }
        }
        if !saw_touch
            && self.latest_force.is_none()
            && let Some(f) = mt_force
            && f.is_finite()
            && f > 0.0
        {
            self.latest_force = Some(f64::from(f).clamp(0.0, 1.0));
            self.active_hardware_stylus = true;
        }
    }

    /// Injects a hardware stylus sample (e.g. from native Wayland/XInput2/WinTab/NSEvent backend).
    pub fn feed_external_stylus(&mut self, sample: StylusSample) {
        self.latest_force = sample
            .pressure
            .filter(|p| p.is_finite())
            .map(|p| p.clamp(0.0, 1.0));
        self.latest_tilt = (
            if sample.tilt_x.is_finite() {
                sample.tilt_x
            } else {
                0.0
            },
            if sample.tilt_y.is_finite() {
                sample.tilt_y
            } else {
                0.0
            },
        );
        self.eraser_tip_active = sample.is_eraser_tip;
        self.active_hardware_stylus = sample.pressure.is_some();
    }

    /// Clears injected/cached hardware stylus state back to mouse mode.
    pub fn clear_hardware_stylus(&mut self) {
        self.latest_force = None;
        self.latest_tilt = (0.0, 0.0);
        self.eraser_tip_active = false;
        self.active_hardware_stylus = false;
    }

    /// Resolves effective normalized pressure in `0.0..=1.0` from hardware force or mouse speed.
    pub fn resolve_pressure(&self, settings: &TabletSettings, speed_px_per_sec: f64) -> f64 {
        if !settings.use_pressure {
            return 1.0;
        }
        let lo = f64::from(settings.min_pressure).clamp(0.0, 0.95);
        let hi = f64::from(settings.max_pressure).clamp(lo + 0.05, 1.0);
        let remap = |p: f64| lo + p.clamp(0.0, 1.0) * (hi - lo);
        if let Some(raw) = self.latest_force {
            return remap(settings.pressure_curve.apply(raw));
        }
        if settings.mouse_velocity_pressure {
            let speed = if speed_px_per_sec.is_finite() {
                speed_px_per_sec.max(0.0)
            } else {
                0.0
            };
            let raw = (1.0 - (speed / 2200.0)).clamp(0.25, 1.0);
            return remap(settings.pressure_curve.apply(raw));
        }
        remap(0.85)
    }

    pub fn current_tilt(&self) -> (f64, f64) {
        self.latest_tilt
    }

    pub fn is_eraser_tip_active(&self) -> bool {
        self.eraser_tip_active
    }

    pub fn has_hardware_pressure(&self) -> bool {
        self.active_hardware_stylus
    }
}
