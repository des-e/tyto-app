//! A loaded Nemotron 3 Diarization GGUF (written by `scripts/convert_nemotron.py`):
//! hyper-parameters, the tensors the graph reads, and the GPU copy of them when a
//! GPU backend exists.

use std::ffi::CString;
use std::path::Path;
use std::ptr;

use crate::sf_gguf::{f32_kv, string_kv, tensor, u32_kv};
use crate::sf_ops::{sys, Tensor};
use crate::sf_weights::{DeviceWeights, SfError, SfResult};

pub(crate) const ARCHITECTURE: &str = "nemotron3_diarization";

#[derive(Debug, Clone)]
pub struct Hparams {
    pub d_model: i64,
    pub n_layers: i64,
    pub n_heads: i64,
    pub n_mels: usize,
    pub subsampling: usize,
    pub rope_theta: f32,
    pub head_hidden: i64,
    pub n_speakers: usize,
    pub chunk_length: usize,
    pub chunk_right_context: usize,
    pub fifo_length: usize,
    pub spkcache_update_period: usize,
    pub spkcache_length: usize,
    pub spkcache_silence_frames: usize,
    pub pred_score_threshold: f32,
    pub latest_frames_score_boost: f32,
    pub strong_boost_rate: f32,
    pub weak_boost_rate: f32,
    pub min_positive_scores_rate: f32,
    pub n_fft: usize,
    pub win_length: usize,
    pub hop_length: usize,
    pub preemphasis: f32,
}

pub(crate) struct Layer {
    pub ln1_w: Tensor,
    pub ln1_b: Tensor,
    pub q_w: Tensor,
    pub k_w: Tensor,
    pub v_w: Tensor,
    pub o_w: Tensor,
    pub o_b: Tensor,
    pub ln2_w: Tensor,
    pub ln2_b: Tensor,
    pub fc1_w: Tensor,
    pub fc1_b: Tensor,
    pub fc2_w: Tensor,
    pub fc2_b: Tensor,
}

pub(crate) struct Tensors {
    pub embed_w: Tensor,
    pub in_norm_w: Tensor,
    pub in_norm_b: Tensor,
    pub layers: Vec<Layer>,
    pub out_norm_w: Tensor,
    pub out_norm_b: Tensor,
    pub proj_w: Tensor,
    pub proj_b: Tensor,
    pub up_w: [Tensor; 3],
    pub up_b: Tensor,
    pub dense_w: Tensor,
    pub dense_b: Tensor,
    pub out_w: Tensor,
    pub out_b: Tensor,
}

pub struct Weights {
    gguf: *mut sys::gguf_context,
    cpu: *mut sys::ggml_context,
    device: Option<DeviceWeights>,
    pub hparams: Hparams,
    pub(crate) tensors: Tensors,
}

// Same contract as `SortformerWeights`: the contexts are only touched from one thread at a time.
unsafe impl Send for Weights {}

impl Drop for Weights {
    fn drop(&mut self) {
        self.device = None;
        unsafe {
            sys::ggml_free(self.cpu);
            sys::gguf_free(self.gguf);
        }
    }
}

/// `general.architecture` of a GGUF, read without loading its tensors.
pub(crate) fn architecture(path: &Path) -> SfResult<String> {
    let c_path = CString::new(path.to_string_lossy().as_bytes()).map_err(|_| SfError::InvalidPath)?;
    unsafe {
        let gguf = sys::gguf_init_from_file(
            c_path.as_ptr(),
            sys::gguf_init_params {
                no_alloc: true,
                ctx: ptr::null_mut(),
            },
        );
        if gguf.is_null() {
            return Err(SfError::Load(path.display().to_string()));
        }
        let architecture = string_kv(gguf, "general.architecture");
        sys::gguf_free(gguf);
        architecture
    }
}

impl Weights {
    pub fn load(path: &Path) -> SfResult<Self> {
        let c_path = CString::new(path.to_string_lossy().as_bytes()).map_err(|_| SfError::InvalidPath)?;
        let mut cpu = ptr::null_mut();
        let gguf = unsafe {
            sys::gguf_init_from_file(
                c_path.as_ptr(),
                sys::gguf_init_params {
                    no_alloc: false,
                    ctx: &mut cpu,
                },
            )
        };
        if gguf.is_null() || cpu.is_null() {
            if !gguf.is_null() {
                unsafe { sys::gguf_free(gguf) };
            }
            return Err(SfError::Load(path.display().to_string()));
        }
        let built = unsafe { Self::build(gguf, cpu) };
        built.inspect_err(|_| unsafe {
            sys::ggml_free(cpu);
            sys::gguf_free(gguf);
        })
    }

    unsafe fn build(gguf: *mut sys::gguf_context, cpu: *mut sys::ggml_context) -> SfResult<Self> {
        let architecture = string_kv(gguf, "general.architecture")?;
        if architecture != ARCHITECTURE {
            return Err(SfError::UnsupportedArchitecture(architecture));
        }
        let hparams = read_hparams(gguf)?;
        let device = DeviceWeights::load(cpu)?;
        let tensors = resolve(device.as_ref().map_or(cpu, |device| device.ctx), &hparams)?;
        let mut weights = Self {
            gguf,
            cpu,
            device,
            hparams,
            tensors,
        };
        // ggml aborts the process on an operation the backend lacks (the virtual Metal GPU of GitHub's
        // runners has no matrix product), so a GPU that cannot run the whole graph is not used.
        if weights.device.is_some() && !super::graph::runs_on_device(&weights)? {
            eprintln!("[diarize][nemotron] this GPU lacks an operation of the model, using the CPU");
            weights.device = None;
            weights.tensors = resolve(cpu, &weights.hparams)?;
        }
        Ok(weights)
    }

    /// The backend the weights live on, or null for the CPU copy mapped from the file.
    pub(crate) fn backend(&self) -> sys::ggml_backend_t {
        self.device.as_ref().map_or(ptr::null_mut(), |device| device.backend)
    }

    /// An F32 tensor of the CPU copy: the mel filterbank and the silence embedding are host-side data.
    pub(crate) fn host_f32(&self, name: &str) -> SfResult<Vec<f32>> {
        unsafe {
            let t = tensor(self.cpu, name)?;
            if (*t).type_ != sys::ggml_type_GGML_TYPE_F32 {
                return Err(SfError::Ggml("host tensor is not F32"));
            }
            let n = sys::ggml_nelements(t) as usize;
            Ok(std::slice::from_raw_parts((*t).data as *const f32, n).to_vec())
        }
    }
}

unsafe fn resolve(ctx: *mut sys::ggml_context, hparams: &Hparams) -> SfResult<Tensors> {
    let t = |name: &str| tensor(ctx, name);
    let mut layers = Vec::with_capacity(hparams.n_layers as usize);
    for i in 0..hparams.n_layers {
        let l = |name: &str| tensor(ctx, &format!("blk.{i}.{name}"));
        layers.push(Layer {
            ln1_w: l("ln1.w")?,
            ln1_b: l("ln1.b")?,
            q_w: l("q.w")?,
            k_w: l("k.w")?,
            v_w: l("v.w")?,
            o_w: l("o.w")?,
            o_b: l("o.b")?,
            ln2_w: l("ln2.w")?,
            ln2_b: l("ln2.b")?,
            fc1_w: l("fc1.w")?,
            fc1_b: l("fc1.b")?,
            fc2_w: l("fc2.w")?,
            fc2_b: l("fc2.b")?,
        });
    }
    Ok(Tensors {
        embed_w: t("embed.w")?,
        in_norm_w: t("in_norm.w")?,
        in_norm_b: t("in_norm.b")?,
        layers,
        out_norm_w: t("out_norm.w")?,
        out_norm_b: t("out_norm.b")?,
        proj_w: t("proj.w")?,
        proj_b: t("proj.b")?,
        up_w: [t("up.w0")?, t("up.w1")?, t("up.w2")?],
        up_b: t("up.b")?,
        dense_w: t("cls.dense.w")?,
        dense_b: t("cls.dense.b")?,
        out_w: t("cls.out.w")?,
        out_b: t("cls.out.b")?,
    })
}

unsafe fn read_hparams(g: *const sys::gguf_context) -> SfResult<Hparams> {
    let u = |key: &str| u32_kv(g, &format!("{ARCHITECTURE}.{key}"));
    let f = |key: &str| f32_kv(g, &format!("{ARCHITECTURE}.{key}"));
    Ok(Hparams {
        d_model: u("d_model")?,
        n_layers: u("n_layers")?,
        n_heads: u("n_heads")?,
        n_mels: u("n_mels")? as usize,
        subsampling: u("subsampling")? as usize,
        rope_theta: f("rope_theta")?,
        head_hidden: u("head_hidden")?,
        n_speakers: u("n_speakers")? as usize,
        chunk_length: u("chunk_length")? as usize,
        chunk_right_context: u("chunk_right_context")? as usize,
        fifo_length: u("fifo_length")? as usize,
        spkcache_update_period: u("spkcache_update_period")? as usize,
        spkcache_length: u("spkcache_length")? as usize,
        spkcache_silence_frames: u("spkcache_silence_frames")? as usize,
        pred_score_threshold: f("pred_score_threshold")?,
        latest_frames_score_boost: f("latest_frames_score_boost")?,
        strong_boost_rate: f("strong_boost_rate")?,
        weak_boost_rate: f("weak_boost_rate")?,
        min_positive_scores_rate: f("min_positive_scores_rate")?,
        n_fft: u("n_fft")? as usize,
        win_length: u("win_length")? as usize,
        hop_length: u("hop_length")? as usize,
        preemphasis: f("preemphasis")?,
    })
}
