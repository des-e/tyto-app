//! The Zapformer encoder of GigaAM v4, full context.
//!
//! One utterance at a time, so every frame is valid and the reference's attention
//! and padding masks disappear. The reference pads an odd number of frames to even
//! and masks the extra one; here it exists only for the middle stack, which joins
//! frames in pairs.

use crate::model::{Model, Stack};
use crate::sys;

type Tensor = *mut sys::ggml_tensor;
type Context = *mut sys::ggml_context;

const ROPE_BASE: f32 = 10000.0;
/// GGML_ROPE_TYPE_NORMAL: rotates neighbouring pairs `2i`, `2i + 1`.
const ROPE_NORMAL: i32 = 0;

struct Builder<'a> {
    ctx: Context,
    model: &'a Model,
}

pub(crate) struct EncoderBuild {
    /// Encoder output already projected by `joint.enc`: `[joint_hidden, frames]`.
    pub output: Tensor,
    /// Position inputs, `0..n` each; one per sequence length in use.
    pub positions: [Tensor; 2],
}

pub(crate) unsafe fn build_encoder(ctx: Context, model: &Model, mel: Tensor) -> EncoderBuild {
    let b = Builder { ctx, model };
    let mut x = b.frontend(mel);
    let (dim, frames) = ((*x).ne[0], (*x).ne[1]);
    let even = frames + frames % 2;
    let positions = [frames, even / 2].map(|n| sys::ggml_new_tensor_1d(ctx, sys::ggml_type_GGML_TYPE_I32, n));
    for (index, stack) in model.stacks.iter().enumerate() {
        if stack.joined == 1 {
            x = b.stack(x, index, stack, positions[0]);
            continue;
        }
        if even != frames {
            x = sys::ggml_pad(ctx, x, 0, 1, 0, 0);
        }
        x = sys::ggml_reshape_2d(ctx, x, 2 * dim, even / 2);
        x = b.stack(x, index, stack, positions[1]);
        x = sys::ggml_reshape_2d(ctx, x, dim, even);
        if even != frames {
            x = sys::ggml_cont(ctx, sys::ggml_view_2d(ctx, x, dim, frames, (*x).nb[1], 0));
        }
    }
    let [scale, eps] = model.out_norm;
    x = sys::ggml_scale(ctx, sys::ggml_rms_norm(ctx, x, eps * eps), scale);
    EncoderBuild {
        output: b.linear(x, "joint.enc"),
        positions,
    }
}

impl Builder<'_> {
    unsafe fn weight(&self, name: &str) -> Tensor {
        self.model.tensor(name).expect("validated tensor catalog")
    }

    unsafe fn linear(&self, x: Tensor, name: &str) -> Tensor {
        let y = sys::ggml_mul_mat(self.ctx, self.weight(&format!("{name}.weight")), x);
        sys::ggml_add(self.ctx, y, self.weight(&format!("{name}.bias")))
    }

    unsafe fn norm(&self, x: Tensor, name: &str) -> Tensor {
        let y = sys::ggml_rms_norm(self.ctx, x, 1.0e-6);
        sys::ggml_mul(self.ctx, y, self.weight(&format!("{name}.weight")))
    }

    /// Some GPU backends reject SIGMOID: 1 / (1 + exp(-x)) uses universal ops.
    unsafe fn sigmoid(&self, x: Tensor) -> Tensor {
        let exp = sys::ggml_exp(self.ctx, sys::ggml_scale(self.ctx, x, -1.0));
        let ones = sys::ggml_fill(self.ctx, sys::ggml_dup_tensor(self.ctx, exp), 1.0);
        sys::ggml_div(self.ctx, ones, sys::ggml_add(self.ctx, ones, exp))
    }

    /// The `index`-th of `count` equal parts of the first dimension.
    unsafe fn part(&self, x: Tensor, index: usize, count: i64) -> Tensor {
        let width = (*x).ne[0] / count;
        let offset = index * width as usize * sys::ggml_element_size(x);
        sys::ggml_cont(
            self.ctx,
            sys::ggml_view_2d(self.ctx, x, width, (*x).ne[1], (*x).nb[1], offset),
        )
    }

    unsafe fn conv_bias(&self, x: Tensor, name: &str) -> Tensor {
        let bias = self.weight(&format!("{name}.bias"));
        sys::ggml_add(self.ctx, x, sys::ggml_reshape_4d(self.ctx, bias, 1, 1, (*bias).ne[0], 1))
    }

    /// A 3x3 convolution that sees two frames back and none ahead: pad time on both
    /// sides and drop the rows that looked ahead.
    unsafe fn drop_lookahead(&self, x: Tensor, time: i64) -> Tensor {
        let view = sys::ggml_view_3d(self.ctx, x, (*x).ne[0], time, (*x).ne[2], (*x).nb[1], (*x).nb[2], 0);
        sys::ggml_cont(self.ctx, view)
    }

    /// `[frames, mels]` log-mel to `[dim, frames / 4]`; tensors are `[mel, time, channel]` inside.
    unsafe fn frontend(&self, mel: Tensor) -> Tensor {
        let ctx = self.ctx;
        let mut x = sys::ggml_cont(ctx, sys::ggml_transpose(ctx, mel));
        x = sys::ggml_reshape_4d(ctx, x, (*x).ne[0], (*x).ne[1], 1, 1);
        for (name, stride, pad_mel, pad_time) in [("pre.conv1", 1, 1, 2), ("pre.conv2", 2, 0, 1), ("pre.conv3", 2, 0, 1)] {
            let time = (*x).ne[1];
            let kernel = self.weight(&format!("{name}.weight"));
            let mut y = sys::ggml_conv_2d(ctx, kernel, x, stride, stride, pad_mel, pad_time, 1, 1);
            if stride == 1 {
                y = self.drop_lookahead(y, time);
            }
            x = sys::ggml_silu(ctx, self.conv_bias(y, name));
        }
        x = sys::ggml_add(ctx, x, self.convnext(x));
        let (mels, time, channels) = ((*x).ne[0], (*x).ne[1], (*x).ne[2]);
        x = sys::ggml_cont(ctx, sys::ggml_permute(ctx, x, 0, 2, 1, 3));
        self.linear(sys::ggml_reshape_2d(ctx, x, mels * channels, time), "pre.out")
    }

    unsafe fn convnext(&self, x: Tensor) -> Tensor {
        let ctx = self.ctx;
        let (mels, time, channels) = ((*x).ne[0], (*x).ne[1], (*x).ne[2]);
        let kernel = self.weight("pre.next.dw.weight");
        let data = sys::ggml_reshape_4d(ctx, x, mels, time, 1, channels);
        let cols = sys::ggml_im2col(ctx, kernel, data, 1, 1, 1, 2, 1, 1, true, (*kernel).type_);
        let cols = sys::ggml_reshape_3d(ctx, cols, (*cols).ne[0], (*cols).ne[1] * (*cols).ne[2], channels);
        let y = sys::ggml_mul_mat(ctx, sys::ggml_reshape_3d(ctx, kernel, 9, 1, channels), cols);
        let y = sys::ggml_reshape_3d(ctx, y, mels, time + 2, channels);
        let y = self.conv_bias(self.drop_lookahead(y, time), "pre.next.dw");
        // The pointwise convolutions are linear layers over channels.
        let y = sys::ggml_cont(ctx, sys::ggml_permute(ctx, y, 1, 2, 0, 3));
        let y = sys::ggml_silu(ctx, self.linear(y, "pre.next.pw1"));
        let y = self.linear(y, "pre.next.pw2");
        sys::ggml_cont(ctx, sys::ggml_permute(ctx, y, 2, 0, 1, 3))
    }

    /// Residual stack: the output is a weighted sum of the input and of every layer.
    unsafe fn stack(&self, residual: Tensor, index: usize, stack: &Stack, positions: Tensor) -> Tensor {
        let ctx = self.ctx;
        let name = format!("enc.{index}");
        let projected = sys::ggml_mul_mat(ctx, self.weight(&format!("{name}.proj")), residual);
        let mut sum = sys::ggml_scale(ctx, projected, stack.residual_scales[0]);
        let mut x = sys::ggml_scale(ctx, projected, stack.input_scale);
        for layer in 0..stack.layers {
            x = self.layer(x, &format!("{name}.{layer}"), stack, positions);
            sum = sys::ggml_add(ctx, sum, sys::ggml_scale(ctx, x, stack.residual_scales[layer + 1]));
        }
        sys::ggml_add(
            ctx,
            residual,
            sys::ggml_mul_mat(ctx, self.weight(&format!("{name}.unproj")), sum),
        )
    }

    unsafe fn layer(&self, input: Tensor, name: &str, stack: &Stack, positions: Tensor) -> Tensor {
        let ctx = self.ctx;
        let mut x = sys::ggml_add(ctx, input, self.feed_forward(input, &format!("{name}.ff1")));
        x = sys::ggml_add(ctx, x, self.attention(input, x, &format!("{name}.attn"), stack, positions));
        if stack.convolution {
            x = sys::ggml_add(ctx, x, self.convolution(x, &format!("{name}.conv")));
            x = sys::ggml_add(ctx, x, self.feed_forward(x, &format!("{name}.ff2")));
        }
        let change = sys::ggml_scale(ctx, sys::ggml_sub(ctx, x, input), 0.25);
        self.norm(sys::ggml_add(ctx, input, change), &format!("{name}.norm"))
    }

    unsafe fn feed_forward(&self, x: Tensor, name: &str) -> Tensor {
        let y = sys::ggml_silu(self.ctx, self.linear(x, &format!("{name}.in")));
        self.linear(y, &format!("{name}.out"))
    }

    /// Queries and keys come from the layer input, gated values from the current state.
    unsafe fn attention(&self, input: Tensor, x: Tensor, name: &str, stack: &Stack, positions: Tensor) -> Tensor {
        let ctx = self.ctx;
        let time = (*x).ne[1];
        let (heads, head) = (stack.heads, stack.head_dim);
        let split = |t: Tensor| sys::ggml_reshape_3d(ctx, t, head, heads, time);
        let rope = |t: Tensor| {
            let (null, n) = (std::ptr::null_mut(), head as i32);
            let t = sys::ggml_rope_ext(
                ctx,
                split(t),
                positions,
                null,
                n,
                ROPE_NORMAL,
                0,
                ROPE_BASE,
                1.0,
                0.0,
                1.0,
                0.0,
                0.0,
            );
            sys::ggml_permute(ctx, t, 0, 2, 1, 3)
        };
        let qk = self.linear(self.norm(input, &format!("{name}.norm")), &format!("{name}.qk"));
        let (q, k) = (rope(self.part(qk, 0, 2)), rope(self.part(qk, 1, 2)));
        let vg = self.linear(x, &format!("{name}.vg"));
        let v = sys::ggml_mul(ctx, self.part(vg, 0, 3), self.sigmoid(self.part(vg, 1, 3)));
        let v = sys::ggml_permute(ctx, split(v), 0, 2, 1, 3);
        let k = sys::ggml_cast(ctx, k, sys::ggml_type_GGML_TYPE_F16);
        let v = sys::ggml_cast(ctx, v, sys::ggml_type_GGML_TYPE_F16);
        let y = sys::ggml_flash_attn_ext(ctx, q, k, v, std::ptr::null_mut(), 1.0 / (head as f32).sqrt(), 0.0, 0.0);
        let y = sys::ggml_reshape_2d(ctx, y, heads * head, time);
        self.linear(
            sys::ggml_mul(ctx, y, self.sigmoid(self.part(vg, 2, 3))),
            &format!("{name}.out"),
        )
    }

    unsafe fn convolution(&self, x: Tensor, name: &str) -> Tensor {
        let ctx = self.ctx;
        let gated = self.linear(x, &format!("{name}.in"));
        let (value, gate) = (self.part(gated, 0, 2), self.part(gated, 1, 2));
        let (dim, time) = ((*value).ne[0], (*value).ne[1]);
        let turned = sys::ggml_cont(ctx, sys::ggml_transpose(ctx, value));
        let mean = sys::ggml_reshape_1d(ctx, sys::ggml_mean(ctx, turned), dim);
        let mean = sys::ggml_mul(ctx, mean, self.weight(&format!("{name}.mean")));

        let kernel = self.weight(&format!("{name}.dw.weight"));
        let size = (*kernel).ne[0];
        let data = sys::ggml_reshape_4d(ctx, turned, time, 1, 1, dim);
        let kernel4 = sys::ggml_reshape_4d(ctx, kernel, size, 1, 1, dim);
        let pad = (size as i32 - 1) / 2;
        let cols = sys::ggml_im2col(ctx, kernel4, data, 1, 1, pad, 0, 1, 1, true, (*kernel).type_);
        let cols = sys::ggml_reshape_3d(ctx, cols, size, time, dim);
        let y = sys::ggml_mul_mat(ctx, sys::ggml_reshape_3d(ctx, kernel, size, 1, dim), cols);
        let y = sys::ggml_cont(ctx, sys::ggml_transpose(ctx, sys::ggml_reshape_2d(ctx, y, time, dim)));

        let y = sys::ggml_add(ctx, y, self.weight(&format!("{name}.dw.bias")));
        let y = sys::ggml_mul(ctx, sys::ggml_add(ctx, y, mean), self.sigmoid(gate));
        self.linear(sys::ggml_silu(ctx, y), &format!("{name}.out"))
    }
}
