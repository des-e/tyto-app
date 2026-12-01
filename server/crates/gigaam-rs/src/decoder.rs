//! Greedy RNN-T search. One 320-unit LSTM step per emitted token and one joint
//! evaluation per frame: cheaper in plain Rust than building GGML graphs.

const MAX_SYMBOLS_PER_FRAME: usize = 10;

#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub id: u32,
    pub frame: usize,
}

/// Head weights, copied out of the GGUF as plain row-major `f32` matrices.
pub(crate) struct Decoder {
    pub hidden: usize,
    pub blank: u32,
    pub embed: Vec<f32>,
    pub w_ih: Vec<f32>,
    pub w_hh: Vec<f32>,
    pub lstm_bias: Vec<f32>,
    pub pred_w: Vec<f32>,
    pub pred_b: Vec<f32>,
    pub out_w: Vec<f32>,
    pub out_b: Vec<f32>,
}

#[inline(always)]
fn dot_lanes(a: &[f32], b: &[f32]) -> f32 {
    let mut lanes = [0.0f32; 16];
    let (xs, ys) = (a.chunks_exact(16), b.chunks_exact(16));
    let tail: f32 = xs.remainder().iter().zip(ys.remainder()).map(|(x, y)| x * y).sum();
    for (x, y) in xs.zip(ys) {
        for i in 0..16 {
            lanes[i] += x[i] * y[i];
        }
    }
    lanes.iter().sum::<f32>() + tail
}

/// `out = matrix * x`, row-major.
fn mat_vec(matrix: &[f32], x: &[f32], out: &mut [f32]) {
    for (row, value) in matrix.chunks_exact(x.len()).zip(out) {
        *value = dot_lanes(row, x);
    }
}

fn sigmoid(x: f32) -> f32 {
    1.0 / (1.0 + (-x).exp())
}

impl Decoder {
    /// One LSTM step (torch gate order: input, forget, cell, output).
    fn step(&self, input: &[f32], h: &mut [f32], c: &mut [f32]) {
        let n = self.hidden;
        let mut gates = vec![0.0; 4 * n];
        let mut recurrent = vec![0.0; 4 * n];
        mat_vec(&self.w_ih, input, &mut gates);
        mat_vec(&self.w_hh, h, &mut recurrent);
        for ((gate, r), bias) in gates.iter_mut().zip(&recurrent).zip(&self.lstm_bias) {
            *gate += r + bias;
        }
        for j in 0..n {
            c[j] = sigmoid(gates[n + j]) * c[j] + sigmoid(gates[j]) * gates[2 * n + j].tanh();
            h[j] = sigmoid(gates[3 * n + j]) * c[j].tanh();
        }
    }

    /// The predictor output for `h`, projected by `joint.pred`.
    fn project(&self, h: &[f32]) -> Vec<f32> {
        let mut out = vec![0.0; self.pred_b.len()];
        mat_vec(&self.pred_w, h, &mut out);
        for (value, bias) in out.iter_mut().zip(&self.pred_b) {
            *value += bias;
        }
        out
    }

    /// `encoded` is `[frames, joint_hidden]`, already projected by `joint.enc`.
    pub fn decode(&self, encoded: &[f32]) -> Vec<Token> {
        let mut h = vec![0.0; self.hidden];
        let mut c = vec![0.0; self.hidden];
        // The search starts from an all-zero embedding.
        self.step(&vec![0.0; self.hidden], &mut h, &mut c);
        let mut pred = self.project(&h);
        let mut joined = vec![0.0; pred.len()];
        let mut logits = vec![0.0; self.out_b.len()];
        let mut tokens = Vec::new();
        for (frame, enc) in encoded.chunks_exact(pred.len()).enumerate() {
            for _ in 0..MAX_SYMBOLS_PER_FRAME {
                for ((value, e), p) in joined.iter_mut().zip(enc).zip(&pred) {
                    *value = (e + p).max(0.0);
                }
                mat_vec(&self.out_w, &joined, &mut logits);
                let mut best = (0, f32::NEG_INFINITY);
                for (id, (logit, bias)) in logits.iter().zip(&self.out_b).enumerate() {
                    if logit + bias > best.1 {
                        best = (id, logit + bias);
                    }
                }
                let id = best.0 as u32;
                if id == self.blank {
                    break;
                }
                tokens.push(Token { id, frame });
                let start = best.0 * self.hidden;
                self.step(&self.embed[start..start + self.hidden], &mut h, &mut c);
                pred = self.project(&h);
            }
        }
        tokens
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dot_covers_lanes_and_tail() {
        let a: Vec<f32> = (0..19).map(|i| i as f32).collect();
        assert_eq!(dot_lanes(&a, &[2.0; 19]), 342.0);
    }
}
