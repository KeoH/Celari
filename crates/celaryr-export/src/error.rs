use thiserror::Error;

/// Errors produced by `celaryr-export` pipelines.
#[derive(Debug, Error)]
pub enum ExportError {
    #[error("timeline evaluation failed: {0}")]
    Timeline(#[from] celaryr_timeline::TimelineError),

    #[error("audio mixing failed: {0}")]
    Audio(#[from] celaryr_audio::AudioError),

    #[error("rendering failed: {0}")]
    Render(#[from] celaryr_render::RenderError),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("PNG encoding failed: {0}")]
    PngEncoding(String),

    #[error("WAV encoding failed: {0}")]
    WavEncoding(String),

    #[error("JSON serialization failed: {0}")]
    Json(#[from] serde_json::Error),

    #[error("invalid export configuration: {0}")]
    InvalidConfig(String),

    #[error("ffmpeg binary not found (searched: {searched})")]
    FfmpegNotFound { searched: String },

    #[error("ffmpeg exited with status {exit_code:?}: {stderr}")]
    FfmpegFailed {
        exit_code: Option<i32>,
        stderr: String,
    },

    #[error("export cancelled")]
    Cancelled,
}

impl From<png::EncodingError> for ExportError {
    fn from(err: png::EncodingError) -> Self {
        Self::PngEncoding(err.to_string())
    }
}

impl From<hound::Error> for ExportError {
    fn from(err: hound::Error) -> Self {
        Self::WavEncoding(err.to_string())
    }
}
