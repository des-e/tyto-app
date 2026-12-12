//! The Arrival-Order Speaker Cache and FIFO of Nemotron, ported from `Nemotron3DiarizationSpeakerCache`
//! (transformers) for one stream. Embeddings are row-major `[frames, d_model]`, probabilities `[frames, n_spk]`.

use super::weights::Hparams;

pub(crate) struct SpeakerCache {
    d: usize,
    n_spk: usize,
    subsampling: usize,
    fifo_length: usize,
    update_period: usize,
    cache_length: usize,
    silence_frames: usize,
    threshold: f32,
    latest_boost: f32,
    min_positive: usize,
    strong_boosted: usize,
    weak_boosted: usize,
    silence: Vec<f32>,

    embeds: Vec<f32>,
    probs: Vec<f32>,
    fifo: Vec<f32>,
    compressed: bool,
}

impl SpeakerCache {
    pub(crate) fn new(hp: &Hparams, silence: Vec<f32>) -> Self {
        let budget = (hp.spkcache_length / hp.n_speakers - hp.spkcache_silence_frames) as f32;
        Self {
            d: hp.d_model as usize,
            n_spk: hp.n_speakers,
            subsampling: hp.subsampling,
            fifo_length: hp.fifo_length,
            update_period: hp.spkcache_update_period,
            cache_length: hp.spkcache_length,
            silence_frames: hp.spkcache_silence_frames,
            threshold: hp.pred_score_threshold,
            latest_boost: hp.latest_frames_score_boost,
            min_positive: (budget * hp.min_positive_scores_rate).floor() as usize,
            strong_boosted: (budget * hp.strong_boost_rate).floor() as usize,
            weak_boosted: (budget * hp.weak_boost_rate).floor() as usize,
            silence,
            embeds: Vec::new(),
            probs: Vec::new(),
            fifo: Vec::new(),
            compressed: false,
        }
    }

    fn cache_frames(&self) -> usize {
        self.embeds.len() / self.d
    }

    fn fifo_frames(&self) -> usize {
        self.fifo.len() / self.d
    }

    /// `[cache | fifo]`, the prefix every step attends to.
    pub(crate) fn prefix(&self) -> Vec<f32> {
        [self.embeds.as_slice(), self.fifo.as_slice()].concat()
    }

    /// Pushes a step's chunk frames (`chunk_embeds`, the first `num_chunk` frames after the prefix) to the FIFO,
    /// moving the oldest to the cache when it overflows. `logits` cover the whole step input at the mel rate.
    pub(crate) fn update(&mut self, chunk_embeds: &[f32], logits: &[f32]) {
        let (d, n_spk) = (self.d, self.n_spk);
        let n_cache = self.cache_frames();
        let n_fifo = self.fifo_frames();
        let probs = self.pool(logits);
        let n_chunk = chunk_embeds.len() / d;
        let chunk_start = n_cache + n_fifo;

        let mut fifo = std::mem::take(&mut self.fifo);
        fifo.extend_from_slice(chunk_embeds);
        let total = n_fifo + n_chunk;
        let popped = if total <= self.fifo_length {
            0
        } else {
            self.update_period.max(total - self.fifo_length).min(total)
        };
        if popped > 0 {
            let fifo_probs = [
                &probs[n_cache * n_spk..(n_cache + n_fifo) * n_spk],
                &probs[chunk_start * n_spk..(chunk_start + n_chunk) * n_spk],
            ]
            .concat();
            // an uncompressed cache still holds plain chunk frames, whose probabilities this step re-estimates
            let stored = if self.compressed {
                self.probs.clone()
            } else {
                probs[..n_cache * n_spk].to_vec()
            };
            let mut cache_embeds = std::mem::take(&mut self.embeds);
            cache_embeds.extend_from_slice(&fifo[..popped * d]);
            let mut cache_probs = stored;
            cache_probs.extend_from_slice(&fifo_probs[..popped * n_spk]);
            fifo.drain(..popped * d);
            if cache_embeds.len() / d > self.cache_length {
                (cache_embeds, cache_probs) = self.compress(&cache_embeds, &cache_probs);
                self.compressed = true;
            }
            self.embeds = cache_embeds;
            self.probs = cache_probs;
        }
        self.fifo = fifo;
    }

    /// Sigmoid, then the mean over each group of `subsampling` mel frames: probabilities at the encoder rate.
    fn pool(&self, logits: &[f32]) -> Vec<f32> {
        let n_spk = self.n_spk;
        let frames = logits.len() / n_spk / self.subsampling;
        let mut out = vec![0.0f32; frames * n_spk];
        for f in 0..frames {
            for s in 0..n_spk {
                let sum: f32 = (0..self.subsampling)
                    .map(|j| sigmoid(logits[(f * self.subsampling + j) * n_spk + s]))
                    .sum();
                out[f * n_spk + s] = sum / self.subsampling as f32;
            }
        }
        out
    }

    fn frame_scores(&self, probs: &[f32], frames: usize) -> Vec<f32> {
        let n_spk = self.n_spk;
        let half = 0.5f32.ln();
        let mut scores = vec![f32::NEG_INFINITY; frames * n_spk];
        for f in 0..frames {
            let row = &probs[f * n_spk..(f + 1) * n_spk];
            let log_complements: Vec<f32> = row.iter().map(|&p| (1.0 - p).max(self.threshold).ln()).collect();
            let sum: f32 = log_complements.iter().sum();
            for s in 0..n_spk {
                if row[s] > 0.5 {
                    scores[f * n_spk + s] = row[s].max(self.threshold).ln() - log_complements[s] + sum - half;
                }
            }
        }
        for s in 0..n_spk {
            let positive = (0..frames).filter(|&f| scores[f * n_spk + s] > 0.0).count();
            if positive >= self.min_positive {
                for f in 0..frames {
                    let score = &mut scores[f * n_spk + s];
                    // speech frames that score no better than chance are dropped once the speaker has enough good ones
                    if *score <= 0.0 && probs[f * n_spk + s] > 0.5 {
                        *score = f32::NEG_INFINITY;
                    }
                }
            }
        }
        scores
    }

    /// Adds `boost` to the `count` best frames of every speaker.
    fn boost(&self, scores: &mut [f32], frames: usize, count: usize, boost: f32) {
        let n_spk = self.n_spk;
        for s in 0..n_spk {
            let mut order: Vec<usize> = (0..frames).collect();
            order.sort_by(|&a, &b| scores[b * n_spk + s].total_cmp(&scores[a * n_spk + s]).then(a.cmp(&b)));
            for &f in order.iter().take(count) {
                scores[f * n_spk + s] += boost;
            }
        }
    }

    /// Keeps the `cache_length` best frames, grouped by speaker in their original order, with
    /// `silence_frames` slots per speaker taken by the learned silence embedding.
    fn compress(&self, embeds: &[f32], probs: &[f32]) -> (Vec<f32>, Vec<f32>) {
        let (d, n_spk) = (self.d, self.n_spk);
        let frames = embeds.len() / d;
        let mut scores = self.frame_scores(probs, frames);
        for score in scores.iter_mut().skip(self.cache_length * n_spk) {
            *score += self.latest_boost;
        }
        let half = 0.5f32.ln();
        self.boost(&mut scores, frames, self.strong_boosted, -2.0 * half);
        self.boost(&mut scores, frames, self.weak_boosted, -half);

        // speaker-major flat scores, each speaker followed by its silence slots (always kept)
        let scored = frames + self.silence_frames;
        let mut flat: Vec<(f32, usize)> = Vec::with_capacity(scored * n_spk);
        for s in 0..n_spk {
            for f in 0..scored {
                let score = if f < frames { scores[f * n_spk + s] } else { f32::INFINITY };
                flat.push((score, s * scored + f));
            }
        }
        flat.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        let sentinel = scored * n_spk;
        let mut picked: Vec<usize> = flat
            .iter()
            .take(self.cache_length)
            .map(|&(score, index)| if score == f32::NEG_INFINITY { sentinel } else { index })
            .collect();
        picked.sort_unstable();

        let mut out_embeds = Vec::with_capacity(self.cache_length * d);
        let mut out_probs = Vec::with_capacity(self.cache_length * n_spk);
        for index in picked {
            let frame = if index == sentinel {
                frames
            } else {
                (index % scored).min(frames)
            };
            if frame == frames {
                out_embeds.extend_from_slice(&self.silence);
                out_probs.extend(std::iter::repeat_n(0.0, n_spk));
            } else {
                out_embeds.extend_from_slice(&embeds[frame * d..(frame + 1) * d]);
                out_probs.extend_from_slice(&probs[frame * n_spk..(frame + 1) * n_spk]);
            }
        }
        (out_embeds, out_probs)
    }
}

fn sigmoid(x: f32) -> f32 {
    1.0 / (1.0 + (-x).exp())
}
