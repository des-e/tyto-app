//! Native GigaAM v4 (RNN-T) inference built on vibe-server's shared GGML runtime.
//!
//! The encoder is a Zapformer and runs on GGML; the
//! one-layer LSTM decoder is small enough to run in plain Rust.

mod decoder;
mod encoder;
mod load;
mod mel;
mod model;
mod runtime;
mod segment;
mod tokenizer;

pub use decoder::Token;
pub use ggml_rs_sys as sys;
pub use model::{LongFormTranscription, Model, ModelInfo, Transcription};
pub use segment::vad_options;
pub use tokenizer::Tokenizer;

/// Encoder frames last 40 ms: a 10 ms hop, subsampled four times.
pub const FRAME_CENTISECONDS: i64 = 4;
pub(crate) const FRAME_SAMPLES: usize = 640;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("model path contains an interior NUL")]
    InvalidPath,
    #[error("failed to load GGUF model: {0}")]
    Load(String),
    #[error("missing GGUF metadata key: {0}")]
    MissingMetadata(&'static str),
    #[error("unsupported model architecture {0:?}; expected gigaam")]
    UnsupportedArchitecture(String),
    #[error("model is missing tensor {0}, or it has an unexpected shape")]
    MissingTensor(String),
    #[error("GigaAM recognizes Russian and English, not {0:?}")]
    UnsupportedLanguage(String),
    #[error("GGML operation failed: {0}")]
    Ggml(&'static str),
    #[error("VAD failed: {0}")]
    Vad(String),
    #[error("transcription aborted")]
    Aborted,
}

pub type Result<T> = std::result::Result<T, Error>;
