//! torchaudio's MelSpectrogram as GigaAM uses it: 320-point FFT, periodic
//! Hann window, no centering, 64 HTK filters without normalization, natural log.

use rayon::prelude::*;
use rustfft::num_complex::Complex32;
use rustfft::{Fft, FftPlanner};
use std::sync::Arc;

const N_FFT: usize = 320;
const HOP: usize = 160;
const BINS: usize = N_FFT / 2 + 1;
pub(crate) const MELS: usize = 64;

pub(crate) struct MelFeatures {
    /// Row-major `[MELS, frames]`.
    pub data: Vec<f32>,
    pub frames: usize,
}

pub(crate) struct MelFrontend {
    window: Vec<f32>,
    filters: Vec<f32>,
    fft: Arc<dyn Fft<f32>>,
}

impl MelFrontend {
    pub fn new() -> Self {
        let window = (0..N_FFT)
            .map(|i| (0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / N_FFT as f64).cos()) as f32)
            .collect();
        Self {
            window,
            filters: filterbank(),
            fft: FftPlanner::new().plan_fft_forward(N_FFT),
        }
    }

    pub fn compute(&self, pcm: &[f32]) -> MelFeatures {
        let frames = if pcm.len() < N_FFT { 0 } else { (pcm.len() - N_FFT) / HOP + 1 };
        let rows: Vec<[f32; MELS]> = (0..frames)
            .into_par_iter()
            .map(|t| {
                let mut frame: Vec<Complex32> = pcm[t * HOP..t * HOP + N_FFT]
                    .iter()
                    .zip(&self.window)
                    .map(|(sample, weight)| Complex32::new(sample * weight, 0.0))
                    .collect();
                self.fft.process(&mut frame);
                let mut row = [0.0; MELS];
                for (value, filter) in row.iter_mut().zip(self.filters.chunks_exact(BINS)) {
                    let energy: f32 = filter.iter().zip(&frame).map(|(weight, bin)| weight * bin.norm_sqr()).sum();
                    *value = energy.clamp(1e-9, 1e9).ln();
                }
                row
            })
            .collect();
        let mut data = vec![0.0; MELS * frames];
        for (t, row) in rows.iter().enumerate() {
            for (m, value) in row.iter().enumerate() {
                data[m * frames + t] = *value;
            }
        }
        MelFeatures { data, frames }
    }
}

fn filterbank() -> Vec<f32> {
    let to_mel = |hz: f64| 2595.0 * (1.0 + hz / 700.0).log10();
    let to_hz = |mel: f64| 700.0 * (10f64.powf(mel / 2595.0) - 1.0);
    let top = to_mel(8000.0);
    let points: Vec<f64> = (0..MELS + 2).map(|i| to_hz(top * i as f64 / (MELS + 1) as f64)).collect();
    let mut filters = vec![0.0; MELS * BINS];
    for m in 0..MELS {
        for k in 0..BINS {
            let hz = 8000.0 * k as f64 / (BINS - 1) as f64;
            let up = (hz - points[m]) / (points[m + 1] - points[m]);
            let down = (points[m + 2] - hz) / (points[m + 2] - points[m + 1]);
            filters[m * BINS + k] = up.min(down).max(0.0) as f32;
        }
    }
    filters
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn geometry_matches_uncentered_stft() {
        let frontend = MelFrontend::new();
        let features = frontend.compute(&vec![0.0; 16_000]);
        assert_eq!((features.data.len(), features.frames), (64 * 99, 99));
        // Silence sits on the clamp floor.
        assert!(features.data.iter().all(|value| (value - 1e-9f32.ln()).abs() < 1e-4));
        assert_eq!(frontend.compute(&[0.0; 319]).frames, 0);
    }
}
