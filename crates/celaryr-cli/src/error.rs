use thiserror::Error;

/// Structured error type for headless `celaryr-cli` operations.
#[derive(Debug, Error)]
pub enum CliError {
    #[error("invalid CLI arguments: {0}")]
    InvalidArgs(String),

    #[error("invalid operation at index {index}: {message}")]
    InvalidOp { index: usize, message: String },

    #[error("reference not found ({kind}): {reference}")]
    NotFound { kind: &'static str, reference: String },

    #[error("ambiguous {kind} reference '{reference}': matches {count} items")]
    AmbiguousRef {
        kind: &'static str,
        reference: String,
        count: usize,
    },

    #[error("SVG path parse error: {0}")]
    SvgPath(String),

    #[error("model error: {0}")]
    Model(#[from] celaryr_model::ModelError),

    #[error("vector error: {0}")]
    Vector(#[from] celaryr_vector::VectorError),

    #[error("timeline error: {0}")]
    Timeline(#[from] celaryr_timeline::TimelineError),

    #[error("audio error: {0}")]
    Audio(#[from] celaryr_audio::AudioError),

    #[error("render error: {0}")]
    Render(#[from] celaryr_render::RenderError),

    #[error("export error: {0}")]
    Export(#[from] celaryr_export::ExportError),

    #[error("image decode/encode error: {0}")]
    Image(#[from] image::ImageError),

    #[error("PNG encode error: {0}")]
    Png(#[from] png::EncodingError),

    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

pub type CliResult<T> = Result<T, CliError>;
