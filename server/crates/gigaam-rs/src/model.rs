//! The loaded model: running the encoder on a chunk and walking a recording.

use std::time::Instant;

use crate::decoder::{Decoder, Token};
use crate::encoder::build_encoder;
use crate::mel::{MelFrontend, MELS};
use crate::runtime::{accelerated_runtime, Graph, Input};
use crate::segment::{keep_words, split_sentences};
use crate::{sys, Error, Result, Tokenizer, FRAME_SAMPLES};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelInfo {
    pub architecture: String,
    pub variant: String,
    pub languages: Vec<String>,
    pub language_detection: bool,
    pub predictor_hidden: i32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Transcription {
    pub text: String,
    pub tokens: Vec<Token>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct LongFormTranscription {
    pub segments: Vec<Transcription>,
}

/// One Zapformer stack.
pub(crate) struct Stack {
    /// How many neighbouring frames are joined into one.
    pub joined: i64,
    pub dimension: i64,
    pub layers: usize,
    pub heads: i64,
    pub head_dim: i64,
    /// Whether layers have a convolution and a second feed-forward.
    pub convolution: bool,
    pub kernel: i64,
    pub input_scale: f32,
    pub residual_scales: Vec<f32>,
}

/// The GGML context owns the host copy of every weight, so it lives as long as the model.
pub struct Model {
    pub(crate) gguf: *mut sys::gguf_context,
    pub(crate) weights: *mut sys::ggml_context,
    pub(crate) info: ModelInfo,
    pub(crate) tokenizer: Tokenizer,
    pub(crate) stacks: Vec<Stack>,
    /// Scale and epsilon of the encoder's output normalization.
    pub(crate) out_norm: [f32; 2],
    pub(crate) decoder: Decoder,
    pub(crate) mel: MelFrontend,
    pub(crate) device: Option<DeviceWeights>,
}

pub(crate) struct DeviceWeights {
    pub(crate) ctx: *mut sys::ggml_context,
    pub(crate) buffer: sys::ggml_backend_buffer_t,
    pub(crate) backend: sys::ggml_backend_t,
}

impl Drop for DeviceWeights {
    fn drop(&mut self) {
        unsafe {
            sys::ggml_backend_buffer_free(self.buffer);
            sys::ggml_free(self.ctx);
            sys::ggml_backend_free(self.backend);
        }
    }
}

impl Drop for Model {
    fn drop(&mut self) {
        unsafe {
            sys::ggml_free(self.weights);
            sys::gguf_free(self.gguf);
        }
    }
}

unsafe impl Send for Model {}

impl Model {
    pub fn info(&self) -> &ModelInfo {
        &self.info
    }

    pub fn tokenizer(&self) -> &Tokenizer {
        &self.tokenizer
    }

    pub fn transcribe(&self, vad: &mut vad_rs::Vad, samples: &[f32], language: &str) -> Result<LongFormTranscription> {
        self.transcribe_with(vad, samples, language, || false, |_| {}, |_| {})
    }

    pub fn transcribe_with(
        &self,
        vad: &mut vad_rs::Vad,
        samples: &[f32],
        language: &str,
        mut should_abort: impl FnMut() -> bool,
        mut on_segment: impl FnMut(&Transcription),
        mut on_progress: impl FnMut(i32),
    ) -> Result<LongFormTranscription> {
        if language != "auto" && !self.info.languages.iter().any(|known| known == language) {
            return Err(Error::UnsupportedLanguage(language.to_owned()));
        }
        let started = Instant::now();
        on_progress(0);
        let ranges = vad.segments(samples).map_err(|error| Error::Vad(error.to_string()))?;
        let total = ranges.iter().map(|r| r.end_sample - r.start_sample).sum::<usize>().max(1);
        let mut done = 0;
        let mut result = LongFormTranscription::default();
        for (index, range) in ranges.iter().enumerate() {
            if should_abort() {
                return Err(Error::Aborted);
            }
            let offset = range.start_sample / FRAME_SAMPLES;
            let mut tokens = self.recognize(&samples[range.start_sample..range.end_sample])?;
            for token in &mut tokens {
                token.frame += offset;
            }
            // Chunks overlap where speech had no pause to cut at: meet in the middle.
            let middle = |left: usize, right: usize| (left > right).then(|| (left + right) / 2 / FRAME_SAMPLES);
            let from = index
                .checked_sub(1)
                .and_then(|prev| middle(ranges[prev].end_sample, range.start_sample))
                .unwrap_or(0);
            let to = ranges
                .get(index + 1)
                .and_then(|next| middle(range.end_sample, next.start_sample))
                .unwrap_or(usize::MAX);
            let tokens = keep_words(tokens, &self.tokenizer, from, to);
            for segment in split_sentences(&tokens, &self.tokenizer) {
                on_segment(&segment);
                result.segments.push(segment);
            }
            done += range.end_sample - range.start_sample;
            on_progress((done * 100 / total) as i32);
        }
        eprintln!(
            "[gigaam] total_ms={} chunks={} segments={} audio_s={:.1}",
            started.elapsed().as_millis(),
            ranges.len(),
            result.segments.len(),
            samples.len() as f64 / vad_rs::SAMPLE_RATE as f64
        );
        Ok(result)
    }

    /// Tokens of one chunk, with frames counted from its start.
    pub fn recognize(&self, samples: &[f32]) -> Result<Vec<Token>> {
        Ok(self.decoder.decode(&self.encode(samples)?))
    }

    fn encode(&self, samples: &[f32]) -> Result<Vec<f32>> {
        let features = self.mel.compute(samples);
        if features.frames == 0 {
            return Ok(Vec::new());
        }
        unsafe {
            let runtime = accelerated_runtime(self.device.as_ref().map(|device| device.backend))?;
            let mut graph = Graph::new()?;
            let input = sys::ggml_new_tensor_2d(graph.ctx, sys::ggml_type_GGML_TYPE_F32, features.frames as i64, MELS as i64);
            let built = build_encoder(graph.ctx, self, input);
            graph.output(built.output);
            let counts: Vec<i32> = (0..(*built.positions[0]).ne[0] as i32).collect();
            let halves = &counts[..(*built.positions[1]).ne[0] as usize];
            runtime.execute(
                &mut graph,
                &[
                    (input, Input::F32(&features.data)),
                    (built.positions[0], Input::I32(&counts)),
                    (built.positions[1], Input::I32(halves)),
                ],
            )?;
            let mut data = vec![0.0f32; sys::ggml_nelements(built.output) as usize];
            sys::ggml_backend_tensor_get(built.output, data.as_mut_ptr().cast(), 0, data.len() * 4);
            Ok(data)
        }
    }
}
