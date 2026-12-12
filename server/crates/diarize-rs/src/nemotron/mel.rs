//! Log-mel features of `NemotronAsrStreamingFeatureExtractor` (transformers), offline (`center=True`) mode:
//! preemphasis, `torch.stft` with a symmetric Hann window zero-padded to `n_fft`, power spectrum, the Slaney
//! filterbank shipped in the GGUF, `ln(x + 2^-24)`, no normalization, no dither.
//!
//! It differs from the Sortformer frontend (`host/mel.rs`) in the window: symmetric (`periodic=False`) here.

use ndarray::{Array2, ArrayView2};
use realfft::RealFftPlanner;

const LOG_ZERO_GUARD: f32 = 5.960_464_5e-8; // 2^-24

pub(crate) struct Mel {
    /// `[n_mels, n_fft / 2 + 1]`.
    filterbank: Array2<f32>,
    n_fft: usize,
    win_length: usize,
    hop: usize,
    preemphasis: f32,
}

impl Mel {
    pub(crate) fn new(
        filterbank: Vec<f32>,
        n_mels: usize,
        n_fft: usize,
        win_length: usize,
        hop: usize,
        preemphasis: f32,
    ) -> Option<Self> {
        let filterbank = Array2::from_shape_vec((n_mels, n_fft / 2 + 1), filterbank).ok()?;
        Some(Self {
            filterbank,
            n_fft,
            win_length,
            hop,
            preemphasis,
        })
    }

    pub(crate) fn n_mels(&self) -> usize {
        self.filterbank.nrows()
    }

    /// Features of the valid frames, `floor(len / hop)` of them, row-major `[frames, n_mels]`. The reference
    /// computes one frame more and masks it out.
    pub(crate) fn features(&self, audio: &[f32]) -> Vec<f32> {
        let frames = audio.len() / self.hop;
        if frames == 0 {
            return Vec::new();
        }
        let bins = self.n_fft / 2 + 1;
        let pad = self.n_fft / 2;
        // preemphasis, then centered zero padding (torch.stft(center=True, pad_mode="constant"))
        let mut signal = vec![0.0f32; audio.len() + 2 * pad];
        signal[pad] = audio[0];
        for i in 1..audio.len() {
            signal[pad + i] = audio[i] - self.preemphasis * audio[i - 1];
        }
        let offset = (self.n_fft - self.win_length) / 2;
        let denominator = (self.win_length - 1) as f64;
        let mut window = vec![0.0f32; self.n_fft];
        for i in 0..self.win_length {
            window[offset + i] = (0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / denominator).cos()) as f32;
        }

        let fft = RealFftPlanner::<f32>::new().plan_fft_forward(self.n_fft);
        let mut input = fft.make_input_vec();
        let mut output = fft.make_output_vec();
        let mut scratch = fft.make_scratch_vec();
        let mut power = Array2::<f32>::zeros((frames, bins));
        for frame in 0..frames {
            let start = frame * self.hop;
            for (i, value) in input.iter_mut().enumerate() {
                *value = signal[start + i] * window[i];
            }
            fft.process_with_scratch(&mut input, &mut output, &mut scratch)
                .expect("FFT buffers are sized by the planner");
            for (bin, value) in output.iter().enumerate() {
                power[[frame, bin]] = value.re * value.re + value.im * value.im;
            }
        }
        let filterbank: ArrayView2<f32> = self.filterbank.view();
        let mel = power.dot(&filterbank.t());
        mel.iter().map(|&x| (x + LOG_ZERO_GUARD).ln()).collect()
    }
}
