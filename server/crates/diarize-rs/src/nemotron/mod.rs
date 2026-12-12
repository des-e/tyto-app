//! Speaker diarization with NVIDIA Nemotron 3 Diarization (up to 8 speakers), in-process on ggml.
//!
//! A whole recording is chunked as the transformers forward does it in offline mode: chunks of `chunk_length`
//! encoder frames (80 ms each), each seeing `chunk_right_context` frames ahead and the speaker cache + FIFO behind.
//! Segments are the frames whose speaker probability is above 0.5, as `extract_speaker_dict` makes them.

mod cache;
mod graph;
mod mel;
mod weights;

use std::path::Path;

pub(crate) use weights::{architecture, ARCHITECTURE};

use crate::sf_runtime::Runtime;
use crate::sf_weights::{SfError, SfResult};
use crate::Segment;
use cache::SpeakerCache;
use mel::Mel;
use weights::Weights;

pub struct NemotronDiarizer {
    weights: Weights,
    mel: Mel,
    silence: Vec<f32>,
}

impl NemotronDiarizer {
    pub fn load(path: &Path) -> SfResult<Self> {
        let weights = Weights::load(path)?;
        let hp = &weights.hparams;
        let mel = Mel::new(
            weights.host_f32("preprocessor.fb")?,
            hp.n_mels,
            hp.n_fft,
            hp.win_length,
            hp.hop_length,
            hp.preemphasis,
        )
        .ok_or(SfError::Ggml("mel filterbank shape"))?;
        let silence = weights.host_f32("silence")?;
        Ok(Self { weights, mel, silence })
    }

    pub fn n_speakers(&self) -> usize {
        self.weights.hparams.n_speakers
    }

    /// Log-mel features, row-major `[frames, n_mels]`.
    pub fn features(&self, samples: &[f32]) -> Vec<f32> {
        self.mel.features(samples)
    }

    /// Speaker logits for 16 kHz mono audio, row-major `[frames, n_spk]`, one frame per 10 ms.
    pub fn logits(&self, samples: &[f32]) -> SfResult<Vec<f32>> {
        let features = self.mel.features(samples);
        self.logits_from_features(&features)
    }

    pub fn logits_from_features(&self, features: &[f32]) -> SfResult<Vec<f32>> {
        let hp = &self.weights.hparams;
        let n_mels = self.mel.n_mels();
        let (n_spk, sub, d) = (hp.n_speakers, hp.subsampling, hp.d_model as usize);
        let frames = features.len() / n_mels;
        if frames == 0 {
            return Ok(Vec::new());
        }
        // feature stacking zero-pads the last incomplete group of frames
        let n_embeds = frames.div_ceil(sub);
        let mut mel = features.to_vec();
        mel.resize(n_embeds * sub * n_mels, 0.0);

        let runtime = Runtime::new(self.weights.backend())?;
        let mut cache = SpeakerCache::new(hp, self.silence.clone());
        let mut logits = Vec::with_capacity(n_embeds * sub * n_spk);
        let mut start = 0;
        while start < n_embeds {
            let end = (start + hp.chunk_length).min(n_embeds);
            let context_end = (end + hp.chunk_right_context).min(n_embeds);
            let prefix = cache.prefix();
            let n_prefix = prefix.len() / d;
            let step = graph::run_step(
                &self.weights,
                &runtime,
                &prefix,
                &mel[start * sub * n_mels..context_end * sub * n_mels],
            )?;
            let n_chunk = end - start;
            cache.update(&step.embeds[..n_chunk * d], &step.logits);
            logits.extend_from_slice(&step.logits[n_prefix * sub * n_spk..(n_prefix + n_chunk) * sub * n_spk]);
            start = end;
        }
        logits.truncate(frames * n_spk);
        Ok(logits)
    }

    pub fn diarize(&self, samples: &[f32]) -> SfResult<Vec<Segment>> {
        let logits = self.logits(samples)?;
        let frame_seconds = self.weights.hparams.hop_length as f64 / 16_000.0;
        Ok(segments(&logits, self.n_speakers(), frame_seconds))
    }
}

/// Runs of frames with probability above 0.5 (logit above 0), per speaker, sorted by start then speaker.
fn segments(logits: &[f32], n_spk: usize, frame_seconds: f64) -> Vec<Segment> {
    let frames = logits.len() / n_spk;
    let mut out = Vec::new();
    for speaker in 0..n_spk {
        let mut open: Option<usize> = None;
        for f in 0..=frames {
            let active = f < frames && logits[f * n_spk + speaker] > 0.0;
            match (active, open) {
                (true, None) => open = Some(f),
                (false, Some(begin)) => {
                    out.push(Segment {
                        start: begin as f64 * frame_seconds,
                        end: f as f64 * frame_seconds,
                        speaker_id: speaker,
                    });
                    open = None;
                }
                _ => {}
            }
        }
    }
    out.sort_by(|a, b| a.start.total_cmp(&b.start).then(a.speaker_id.cmp(&b.speaker_id)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segments_are_runs_above_half_sorted_by_start() {
        // two speakers, 6 frames of 10 ms
        let logits = [1.0, -1.0, 1.0, -1.0, -1.0, 2.0, -1.0, 2.0, 3.0, -1.0, 3.0, 0.5];
        let found: Vec<(f64, f64, usize)> = segments(&logits, 2, 0.01)
            .into_iter()
            .map(|s| ((s.start * 100.0).round(), (s.end * 100.0).round(), s.speaker_id))
            .collect();
        assert_eq!(found, vec![(0.0, 2.0, 0), (2.0, 4.0, 1), (4.0, 6.0, 0), (5.0, 6.0, 1)]);
    }
}
