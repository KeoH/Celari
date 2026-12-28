//! Celaryr App: desktop GUI entry point, `tracing_subscriber` logging,
//! panic recovery `.clr` snapshot hook, and headless `--smoke-test` check.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use celaryr_app::app::{CelaryrApp, RecoverySlot};
use celaryr_model::write_recovery_snapshot;
use celaryr_render::{CpuRenderer, StageRenderOptions};
use celaryr_timeline::evaluate_scene;

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let is_smoke_test = args.iter().any(|a| a == "--smoke-test");
    init_logging(is_smoke_test);

    let recovery_slot: RecoverySlot = Arc::new(Mutex::new(None));
    install_panic_recovery_hook(Arc::clone(&recovery_slot));

    if is_smoke_test {
        run_headless_smoke_test();
        return Ok(());
    }

    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Celaryr Studio")
            .with_app_id("celaryr")
            .with_icon(Arc::new(celaryr_app::icons::app_icon_data()))
            .with_decorations(false)
            .with_inner_size([1440.0, 900.0])
            .with_min_inner_size([960.0, 620.0]),
        renderer: eframe::Renderer::Wgpu,
        ..Default::default()
    };

    let initial_project_path: Option<PathBuf> = args
        .iter()
        .skip(1)
        .find(|a| !a.starts_with('-'))
        .map(PathBuf::from);

    let slot_for_app = Arc::clone(&recovery_slot);
    eframe::run_native(
        "celaryr",
        native_options,
        Box::new(move |cc| {
            let mut app = CelaryrApp::new(cc, Some(slot_for_app));
            if let Some(path) = initial_project_path
                && let Err(err) = app.load_from_path(&path)
            {
                let message = format!(
                    "{}: {err}",
                    app.language.t("Failed to open", "Error al abrir")
                );
                app.welcome_state.error = Some(celaryr_app::welcome::WelcomeError {
                    message: message.clone(),
                    failed_path: None,
                });
                app.status_message = Some(message);
            }
            Ok(Box::new(app))
        }),
    )
}

fn init_logging(smoke_test: bool) {
    use tracing_subscriber::filter::{LevelFilter, Targets};
    use tracing_subscriber::layer::SubscriberExt;
    use tracing_subscriber::util::SubscriberInitExt;

    let filter = std::env::var("RUST_LOG")
        .ok()
        .and_then(|s| s.parse::<Targets>().ok())
        .unwrap_or_else(|| {
            let app_level = if smoke_test {
                LevelFilter::INFO
            } else {
                LevelFilter::WARN
            };
            Targets::new()
                .with_default(LevelFilter::ERROR)
                .with_target("celaryr_app", app_level)
                .with_target("celaryr_model", LevelFilter::WARN)
                .with_target("celaryr_vector", LevelFilter::WARN)
                .with_target("celaryr_timeline", LevelFilter::WARN)
                .with_target("celaryr_audio", LevelFilter::WARN)
                .with_target("celaryr_render", LevelFilter::WARN)
                .with_target("celaryr_export", LevelFilter::WARN)
        });

    let _ = tracing_subscriber::registry()
        .with(filter)
        .with(tracing_subscriber::fmt::layer().with_target(false))
        .try_init();
}

fn recovery_directory() -> PathBuf {
    std::env::temp_dir().join("celaryr_recovery")
}

fn install_panic_recovery_hook(slot: RecoverySlot) {
    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic_info| {
        if let Ok(guard) = slot.try_lock()
            && let Some((project, assets)) = guard.as_ref()
        {
            let dir = recovery_directory();
            match write_recovery_snapshot(&dir, &project.metadata.title, project, assets) {
                Ok(path) => {
                    eprintln!("Celaryr recovery snapshot written to {}", path.display());
                }
                Err(err) => {
                    eprintln!("Celaryr failed to write recovery snapshot: {err}");
                }
            }
        }
        prev_hook(panic_info);
    }));
}

fn run_headless_smoke_test() {
    let app = CelaryrApp::new_headless();
    let eval = evaluate_scene(&app.project, 0, 0).expect("scene 0 frame 0 evaluation");
    let mut cpu = CpuRenderer::new(320, 180).expect("CpuRenderer 320x180");
    let mut opts = StageRenderOptions::editor_default();
    opts.target_width = Some(320);
    opts.target_height = Some(180);
    let rgba = cpu
        .render_to_premul_rgba8(&eval, None, None, &opts)
        .expect("headless CPU render");
    assert_eq!(rgba.len(), 320 * 180 * 4);
    tracing::info!(
        "Celaryr headless smoke-test passed (format v{}, rendered {}x{})",
        celaryr_model::Project::CURRENT_FORMAT_VERSION,
        320,
        180
    );
}
