//! One Nemotron step as a ggml graph, after `modeling_nemotron3_diarization.py` (transformers):
//!
//! ```text
//! mel [n_mels * 8, K]  -> embedder (stacked frames -> Linear 1024->512, no bias) -> chunk embeds [512, K]
//! [cached | chunk embeds] [512, T] -> LayerNorm -> 31 x pre-LN block (RoPE self-attention, GELU MLP)
//!   -> LayerNorm -> Linear 512->192 -> sub-pixel Conv1d(192 -> 192*8, k=3, pad 1) -> [192, 8T]
//!   -> ReLU -> Linear 192->192 -> ReLU -> Linear 192->n_spk -> logits [n_spk, 8T]
//! ```
//!
//! The speaker cache and FIFO hold embedder outputs, so the chunk embeds go back to the host with the logits.
//! Positions restart at 0 every step, over the whole concat.

use crate::sf_ops::{layer_norm, linear, sys, Context, Tensor};
use crate::sf_runtime::{Graph, Runtime};
use crate::sf_weights::SfResult;

use super::weights::{Layer, Weights};

pub(crate) struct StepOutput {
    /// Embedder output for the step's mel frames, row-major `[K, d_model]`.
    pub embeds: Vec<f32>,
    /// Logits at the mel frame rate over the whole concat, row-major `[8T, n_spk]`.
    pub logits: Vec<f32>,
}

unsafe fn zeros(ctx: Context, ne0: i64, ne1: i64) -> Tensor {
    sys::ggml_fill(ctx, sys::ggml_new_tensor_2d(ctx, sys::ggml_type_GGML_TYPE_F32, ne0, ne1), 0.0)
}

unsafe fn block(ctx: Context, x: Tensor, pos: Tensor, l: &Layer, w: &Weights) -> Tensor {
    let hp = &w.hparams;
    let time = (*x).ne[1];
    let head_dim = hp.d_model / hp.n_heads;

    let h = layer_norm(ctx, x, l.ln1_w, l.ln1_b);
    let split = |t: Tensor| sys::ggml_reshape_3d(ctx, t, head_dim, hp.n_heads, time);
    // NEOX rotation is transformers' rotate_half: dimension i pairs with i + head_dim / 2.
    let rope = |t: Tensor| {
        sys::ggml_rope_ext(
            ctx,
            t,
            pos,
            std::ptr::null_mut(),
            head_dim as i32,
            sys::GGML_ROPE_TYPE_NEOX as i32,
            0,
            hp.rope_theta,
            1.0,
            0.0,
            1.0,
            0.0,
            0.0,
        )
    };
    let q = rope(split(sys::ggml_mul_mat(ctx, l.q_w, h)));
    let k = rope(split(sys::ggml_mul_mat(ctx, l.k_w, h)));
    let v = split(sys::ggml_mul_mat(ctx, l.v_w, h));

    // [head_dim, n_head, T] -> [head_dim, T, n_head]; scores [T_k, T_q, n_head], softmax over the keys.
    let q = sys::ggml_permute(ctx, q, 0, 2, 1, 3);
    let k = sys::ggml_permute(ctx, k, 0, 2, 1, 3);
    let kq = sys::ggml_mul_mat(ctx, k, q);
    let kq = sys::ggml_soft_max_ext(ctx, kq, std::ptr::null_mut(), 1.0 / (head_dim as f32).sqrt(), 0.0);
    let vt = sys::ggml_cont(ctx, sys::ggml_permute(ctx, v, 1, 2, 0, 3));
    let o = sys::ggml_mul_mat(ctx, vt, kq);
    let o = sys::ggml_cont(ctx, sys::ggml_permute(ctx, o, 0, 2, 1, 3));
    let o = sys::ggml_reshape_2d(ctx, o, hp.d_model, time);
    let x = sys::ggml_add(ctx, x, linear(ctx, l.o_w, o, l.o_b));

    let h = layer_norm(ctx, x, l.ln2_w, l.ln2_b);
    // transformers' "gelu" is the exact, erf one.
    let h = sys::ggml_gelu_erf(ctx, linear(ctx, l.fc1_w, h, l.fc1_b));
    sys::ggml_add(ctx, x, linear(ctx, l.fc2_w, h, l.fc2_b))
}

struct Built {
    mel_in: Tensor,
    cached_in: Option<Tensor>,
    pos: Tensor,
    embeds: Tensor,
    logits: Tensor,
}

/// The step graph over `n_cached` prefix frames and `n_chunk` new encoder frames.
unsafe fn build(graph: &mut Graph, w: &Weights, n_cached: usize, n_chunk: usize) -> Built {
    let hp = &w.hparams;
    let t = &w.tensors;
    let ctx = graph.ctx;
    let time = n_cached + n_chunk;
    let stacked = (hp.n_mels * hp.subsampling) as i64;
    let mel_in = sys::ggml_new_tensor_2d(ctx, sys::ggml_type_GGML_TYPE_F32, stacked, n_chunk as i64);
    let embeds = sys::ggml_mul_mat(ctx, t.embed_w, mel_in);
    let cached_in =
        (n_cached > 0).then(|| sys::ggml_new_tensor_2d(ctx, sys::ggml_type_GGML_TYPE_F32, hp.d_model, n_cached as i64));
    let mut x = match cached_in {
        Some(cached_in) => sys::ggml_concat(ctx, cached_in, embeds, 1),
        None => embeds,
    };
    let pos = sys::ggml_new_tensor_1d(ctx, sys::ggml_type_GGML_TYPE_I32, time as i64);

    x = layer_norm(ctx, x, t.in_norm_w, t.in_norm_b);
    for layer in &t.layers {
        x = block(ctx, x, pos, layer, w);
    }
    x = layer_norm(ctx, x, t.out_norm_w, t.out_norm_b);
    let p = linear(ctx, t.proj_w, x, t.proj_b);

    // Conv1d k=3, pad 1, as three matmuls over the zero-padded sequence shifted by one frame.
    let hidden = hp.head_hidden;
    let padded = sys::ggml_concat(
        ctx,
        sys::ggml_concat(ctx, zeros(ctx, hidden, 1), p, 1),
        zeros(ctx, hidden, 1),
        1,
    );
    let mut up = sys::ggml_add(ctx, sys::ggml_mul_mat(ctx, t.up_w[0], shifted(ctx, padded, 0, time)), t.up_b);
    for tap in 1..3 {
        up = sys::ggml_add(ctx, up, sys::ggml_mul_mat(ctx, t.up_w[tap], shifted(ctx, padded, tap, time)));
    }
    // [hidden * 8, T] -> [hidden, 8T]: output channel u * hidden + c is sub-frame u, channel c.
    let up = sys::ggml_reshape_2d(ctx, up, hidden, (time * hp.subsampling) as i64);

    let h = linear(ctx, t.dense_w, sys::ggml_relu(ctx, up), t.dense_b);
    let logits = linear(ctx, t.out_w, sys::ggml_relu(ctx, h), t.out_b);
    graph.output(logits);
    graph.output(embeds);
    Built {
        mel_in,
        cached_in,
        pos,
        embeds,
        logits,
    }
}

/// Whether the backend the weights were uploaded to supports every operation of a step.
pub(crate) fn runs_on_device(w: &Weights) -> SfResult<bool> {
    let backend = w.backend();
    if backend.is_null() {
        return Ok(true);
    }
    unsafe {
        let mut graph = Graph::new()?;
        build(&mut graph, w, 8, 8);
        let device = sys::ggml_backend_get_device(backend);
        Ok((0..sys::ggml_graph_n_nodes(graph.graph))
            .all(|i| sys::ggml_backend_dev_supports_op(device, sys::ggml_graph_node(graph.graph, i))))
    }
}

/// Runs one step: `cached` is the `[speaker cache | FIFO]` prefix, row-major `[C, d_model]`; `mel` is the step's
/// frames, row-major `[8K, n_mels]` (a multiple of 8 frames), which read as `[n_mels * 8, K]` is the stacking.
pub(crate) fn run_step(w: &Weights, runtime: &Runtime, cached: &[f32], mel: &[f32]) -> SfResult<StepOutput> {
    let hp = &w.hparams;
    let n_cached = cached.len() / hp.d_model as usize;
    let n_chunk = mel.len() / (hp.n_mels * hp.subsampling);
    let positions: Vec<i32> = (0..(n_cached + n_chunk) as i32).collect();
    unsafe {
        let mut graph = Graph::new()?;
        let built = build(&mut graph, w, n_cached, n_chunk);
        // Positions are i32; `execute` uploads raw bytes, so they travel as an f32 slice of the same size.
        let positions_bytes = std::slice::from_raw_parts(positions.as_ptr().cast::<f32>(), positions.len());
        let mut inputs = vec![(built.mel_in, mel), (built.pos, positions_bytes)];
        if let Some(cached_in) = built.cached_in {
            inputs.push((cached_in, cached));
        }
        runtime.execute(&mut graph, &inputs)?;
        Ok(StepOutput {
            embeds: graph.read(built.embeds),
            logits: graph.read(built.logits),
        })
    }
}

/// `time` columns of `padded` starting at column `offset`.
unsafe fn shifted(ctx: Context, padded: Tensor, offset: usize, time: usize) -> Tensor {
    let nb1 = (*padded).nb[1];
    sys::ggml_view_2d(ctx, padded, (*padded).ne[0], time as i64, nb1, offset * nb1)
}
