//! Getting a GigaAM GGUF off disk and into a [`Model`].

use std::ffi::{CStr, CString};
use std::path::Path;
use std::ptr;

use crate::decoder::Decoder;
use crate::encoder::build_encoder;
use crate::mel::{MelFrontend, MELS};
use crate::model::{DeviceWeights, Model, ModelInfo, Stack};
use crate::runtime::Graph;
use crate::{sys, Error, Result, Tokenizer};

/// The GGUF file and its tensors, freed together unless handed over to a [`Model`].
struct File {
    gguf: *mut sys::gguf_context,
    weights: *mut sys::ggml_context,
}

impl File {
    fn open(path: &Path, no_alloc: bool) -> Result<Self> {
        let c_path = CString::new(path.to_string_lossy().as_bytes()).map_err(|_| Error::InvalidPath)?;
        let mut file = Self {
            gguf: ptr::null_mut(),
            weights: ptr::null_mut(),
        };
        let params = sys::gguf_init_params {
            no_alloc,
            ctx: &mut file.weights,
        };
        file.gguf = unsafe { sys::gguf_init_from_file(c_path.as_ptr(), params) };
        if file.gguf.is_null() || file.weights.is_null() {
            return Err(Error::Load(path.display().to_string()));
        }
        Ok(file)
    }

    fn key(&self, name: &'static str) -> Result<i64> {
        let c_name = CString::new(name).unwrap();
        let id = unsafe { sys::gguf_find_key(self.gguf, c_name.as_ptr()) };
        (id >= 0).then_some(id).ok_or(Error::MissingMetadata(name))
    }

    fn string(&self, name: &'static str) -> Result<String> {
        let id = self.key(name)?;
        Ok(unsafe { CStr::from_ptr(sys::gguf_get_val_str(self.gguf, id)) }
            .to_string_lossy()
            .into_owned())
    }

    fn u32(&self, name: &'static str) -> Result<i32> {
        let id = self.key(name)?;
        Ok(unsafe { sys::gguf_get_val_u32(self.gguf, id) } as i32)
    }

    fn strings(&self, name: &'static str) -> Result<Vec<String>> {
        let id = self.key(name)?;
        Ok(unsafe {
            (0..sys::gguf_get_arr_n(self.gguf, id))
                .map(|i| {
                    CStr::from_ptr(sys::gguf_get_arr_str(self.gguf, id, i))
                        .to_string_lossy()
                        .into_owned()
                })
                .collect()
        })
    }

    fn i32s(&self, name: &'static str, count: usize) -> Result<Vec<i32>> {
        let id = self.key(name)?;
        unsafe {
            if sys::gguf_get_kv_type(self.gguf, id) != sys::gguf_type_GGUF_TYPE_ARRAY
                || sys::gguf_get_arr_type(self.gguf, id) != sys::gguf_type_GGUF_TYPE_INT32
                || sys::gguf_get_arr_n(self.gguf, id) != count
            {
                return Err(Error::MissingMetadata(name));
            }
            Ok(std::slice::from_raw_parts(sys::gguf_get_arr_data(self.gguf, id).cast::<i32>(), count).to_vec())
        }
    }

    fn stacks(&self) -> Result<Vec<Stack>> {
        let read = |name| self.i32s(name, 3);
        let joined = read("gigaam.encoder.joined")?;
        if joined.iter().any(|&n| n != 1 && n != 2) {
            return Err(Error::MissingMetadata("gigaam.encoder.joined"));
        }
        let dimension = read("gigaam.encoder.dimension")?;
        let layers = read("gigaam.encoder.layers")?;
        let heads = read("gigaam.encoder.heads")?;
        let head_dim = read("gigaam.encoder.head_dimension")?;
        let kernel = read("gigaam.encoder.kernel")?;
        (0..3)
            .map(|i| {
                let scales = self.floats(&format!("enc.{i}.scales"), [layers[i] as i64 + 2, 1, 1])?;
                Ok(Stack {
                    joined: joined[i] as i64,
                    dimension: dimension[i] as i64,
                    layers: layers[i] as usize,
                    heads: heads[i] as i64,
                    head_dim: head_dim[i] as i64,
                    convolution: kernel[i] > 0,
                    kernel: kernel[i] as i64,
                    input_scale: scales[0],
                    residual_scales: scales[1..].to_vec(),
                })
            })
            .collect()
    }

    fn info(&self) -> Result<ModelInfo> {
        // Checked first: the other keys belong to this architecture only.
        let architecture = self.string("general.architecture")?;
        if architecture != "gigaam" {
            return Err(Error::UnsupportedArchitecture(architecture));
        }
        Ok(ModelInfo {
            architecture,
            variant: self.string("gigaam.variant")?,
            languages: vec!["ru".to_owned(), "en".to_owned()],
            // Both languages, mixed or not, need no choice.
            language_detection: true,
            predictor_hidden: self.u32("gigaam.predictor.hidden")?,
        })
    }

    fn check4(&self, name: &str, shape: [i64; 4]) -> Result<*mut sys::ggml_tensor> {
        lookup_tensor(self.weights, name)
            .filter(|&tensor| unsafe { (*tensor).ne } == shape)
            .ok_or_else(|| Error::MissingTensor(name.to_owned()))
    }

    fn check(&self, name: &str, [a, b, c]: [i64; 3]) -> Result<*mut sys::ggml_tensor> {
        self.check4(name, [a, b, c, 1])
    }

    /// A host `f32` tensor; `shape` is in GGML order.
    fn floats(&self, name: &str, shape: [i64; 3]) -> Result<Vec<f32>> {
        let tensor = self.check(name, shape)?;
        unsafe {
            if (*tensor).type_ != sys::ggml_type_GGML_TYPE_F32 {
                return Err(Error::MissingTensor(name.to_owned()));
            }
            let count = sys::ggml_nelements(tensor) as usize;
            Ok(std::slice::from_raw_parts((*tensor).data.cast::<f32>(), count).to_vec())
        }
    }

    fn check_layer(&self, name: &str, input: i64, output: i64) -> Result<()> {
        self.check(&format!("{name}.weight"), [input, output, 1])?;
        self.check(&format!("{name}.bias"), [output, 1, 1])?;
        Ok(())
    }

    fn check_encoder(&self, info: &ModelInfo, stacks: &[Stack]) -> Result<()> {
        let d = stacks[0].dimension;
        for (name, input, output) in [("pre.conv1", 1, 16), ("pre.conv2", 16, 32), ("pre.conv3", 32, 64)] {
            self.check4(&format!("{name}.weight"), [3, 3, input, output])?;
            self.check(&format!("{name}.bias"), [output, 1, 1])?;
        }
        self.check4("pre.next.dw.weight", [3, 3, 1, 64])?;
        self.check("pre.next.dw.bias", [64, 1, 1])?;
        self.check_layer("pre.next.pw1", 64, 192)?;
        self.check_layer("pre.next.pw2", 192, 64)?;
        // Three convolutions leave 15 of the 64 mel bins.
        debug_assert_eq!(MELS, 64);
        self.check_layer("pre.out", 64 * 15, d)?;
        for (i, stack) in stacks.iter().enumerate() {
            let n = stack.dimension;
            let values = stack.heads * stack.head_dim;
            self.check(&format!("enc.{i}.proj"), [d * stack.joined, n, 1])?;
            self.check(&format!("enc.{i}.unproj"), [n, d * stack.joined, 1])?;
            for layer in 0..stack.layers {
                let p = format!("enc.{i}.{layer}");
                self.check(&format!("{p}.norm.weight"), [n, 1, 1])?;
                self.check(&format!("{p}.attn.norm.weight"), [n, 1, 1])?;
                self.check_layer(&format!("{p}.attn.qk"), n, 2 * values)?;
                self.check_layer(&format!("{p}.attn.vg"), n, 3 * values)?;
                self.check_layer(&format!("{p}.attn.out"), values, n)?;
                self.check_layer(&format!("{p}.ff1.in"), n, 4 * n)?;
                self.check_layer(&format!("{p}.ff1.out"), 4 * n, n)?;
                if stack.convolution {
                    self.check_layer(&format!("{p}.ff2.in"), n, 4 * n)?;
                    self.check_layer(&format!("{p}.ff2.out"), 4 * n, n)?;
                    self.check_layer(&format!("{p}.conv.in"), n, 2 * n)?;
                    self.check_layer(&format!("{p}.conv.out"), n, n)?;
                    self.check(&format!("{p}.conv.mean"), [n, 1, 1])?;
                    self.check(&format!("{p}.conv.dw.weight"), [stack.kernel, 1, n])?;
                    self.check(&format!("{p}.conv.dw.bias"), [n, 1, 1])?;
                }
            }
        }
        self.check_layer("joint.enc", d, info.predictor_hidden as i64)
    }

    fn decoder(&self, hidden: usize, vocabulary: usize) -> Result<Decoder> {
        let h = hidden as i64;
        let classes = vocabulary as i64 + 1;
        Ok(Decoder {
            hidden,
            blank: vocabulary as u32,
            embed: self.floats("pred.embed", [h, classes, 1])?,
            w_ih: self.floats("pred.lstm.w_ih", [h, 4 * h, 1])?,
            w_hh: self.floats("pred.lstm.w_hh", [h, 4 * h, 1])?,
            lstm_bias: self.floats("pred.lstm.bias", [4 * h, 1, 1])?,
            pred_w: self.floats("joint.pred.weight", [h, h, 1])?,
            pred_b: self.floats("joint.pred.bias", [h, 1, 1])?,
            out_w: self.floats("joint.out.weight", [h, classes, 1])?,
            out_b: self.floats("joint.out.bias", [classes, 1, 1])?,
        })
    }
}

impl Drop for File {
    fn drop(&mut self) {
        unsafe {
            if !self.weights.is_null() {
                sys::ggml_free(self.weights);
            }
            if !self.gguf.is_null() {
                sys::gguf_free(self.gguf);
            }
        }
    }
}

impl Model {
    /// Read model metadata without reading tensor data.
    pub fn metadata(path: impl AsRef<Path>) -> Result<ModelInfo> {
        File::open(path.as_ref(), true)?.info()
    }

    /// `gpu_device` is the registry index the `devices` command prints; negative picks the first GPU.
    pub fn load(path: impl AsRef<Path>, gpu_device: i32, no_gpu: bool) -> Result<Self> {
        let mut file = File::open(path.as_ref(), false)?;
        let info = file.info()?;
        let tokenizer = Tokenizer::new(file.strings("tokenizer.ggml.tokens")?);
        let stacks = file.stacks()?;
        file.check_encoder(&info, &stacks)?;
        let out_norm = file.floats("enc.out_norm", [2, 1, 1])?;
        let decoder = file.decoder(info.predictor_hidden as usize, tokenizer.len())?;
        let device = unsafe { DeviceWeights::load(file.weights, gpu_device, no_gpu)? };
        let mut model = Self {
            gguf: std::mem::replace(&mut file.gguf, ptr::null_mut()),
            weights: std::mem::replace(&mut file.weights, ptr::null_mut()),
            info,
            tokenizer,
            stacks,
            out_norm: [out_norm[0], out_norm[1]],
            decoder,
            mel: MelFrontend::new(),
            device,
        };
        if !model.runs_on_device()? {
            eprintln!("[gigaam][load] this GPU lacks an operation of the model, using the CPU");
            model.device = None;
        }
        Ok(model)
    }

    /// The graph runs on one backend, and ggml aborts the process on an operation that backend lacks
    /// (Metal without simdgroup reductions, as on older Intel Macs, has no matrix product).
    fn runs_on_device(&self) -> Result<bool> {
        let Some(device) = &self.device else {
            return Ok(true);
        };
        unsafe {
            let mut graph = Graph::new()?;
            let mel = sys::ggml_new_tensor_2d(graph.ctx, sys::ggml_type_GGML_TYPE_F32, 101, MELS as i64);
            let built = build_encoder(graph.ctx, self, mel);
            graph.output(built.output);
            let unit = sys::ggml_backend_get_device(device.backend);
            Ok((0..sys::ggml_graph_n_nodes(graph.graph))
                .all(|i| sys::ggml_backend_dev_supports_op(unit, sys::ggml_graph_node(graph.graph, i))))
        }
    }

    pub(crate) fn tensor(&self, name: &str) -> Option<*mut sys::ggml_tensor> {
        lookup_tensor(self.device.as_ref().map_or(self.weights, |device| device.ctx), name)
    }
}

unsafe fn gpu_at(index: usize) -> Option<sys::ggml_backend_dev_t> {
    if index >= sys::ggml_backend_dev_count() {
        return None;
    }
    let device = sys::ggml_backend_dev_get(index);
    let kind = sys::ggml_backend_dev_type(device);
    let is_gpu = kind == sys::ggml_backend_dev_type_GGML_BACKEND_DEVICE_TYPE_GPU
        || kind == sys::ggml_backend_dev_type_GGML_BACKEND_DEVICE_TYPE_IGPU;
    is_gpu.then_some(device)
}

fn lookup_tensor(ctx: *mut sys::ggml_context, name: &str) -> Option<*mut sys::ggml_tensor> {
    let name = CString::new(name).ok()?;
    let tensor = unsafe { sys::ggml_get_tensor(ctx, name.as_ptr()) };
    (!tensor.is_null()).then_some(tensor)
}

impl DeviceWeights {
    pub(crate) unsafe fn load(source: *mut sys::ggml_context, gpu_device: i32, no_gpu: bool) -> Result<Option<Self>> {
        if no_gpu || std::env::var_os("GIGAAM_CPU").is_some() {
            return Ok(None);
        }
        // Dynamic Linux GPU backends are registered by loading their
        // modules; static Metal builds treat this as a harmless no-op.
        sys::ggml_backend_load_all();
        let mut backend = match usize::try_from(gpu_device).ok().and_then(|index| gpu_at(index)) {
            Some(device) => sys::ggml_backend_dev_init(device, ptr::null()),
            None => ptr::null_mut(),
        };
        if backend.is_null() {
            backend = sys::ggml_backend_init_by_type(sys::ggml_backend_dev_type_GGML_BACKEND_DEVICE_TYPE_GPU, ptr::null());
        }
        if backend.is_null() {
            // Unified-memory GPUs such as NVIDIA GB10 are classified as
            // IGPU by GGML even though they provide the Vulkan/CUDA backend.
            backend = sys::ggml_backend_init_by_type(sys::ggml_backend_dev_type_GGML_BACKEND_DEVICE_TYPE_IGPU, ptr::null());
        }
        if backend.is_null() {
            return Ok(None);
        }
        let mut count = 0usize;
        let mut tensor = sys::ggml_get_first_tensor(source);
        while !tensor.is_null() {
            count += 1;
            tensor = sys::ggml_get_next_tensor(source, tensor);
        }
        eprintln!("[gigaam][load] uploading_tensors={} backend=gpu", count);
        let ctx = sys::ggml_init(sys::ggml_init_params {
            mem_size: sys::ggml_tensor_overhead() * (count + 32),
            mem_buffer: ptr::null_mut(),
            no_alloc: true,
        });
        if ctx.is_null() {
            sys::ggml_backend_free(backend);
            return Err(Error::Ggml("device weight context"));
        }
        tensor = sys::ggml_get_first_tensor(source);
        while !tensor.is_null() {
            let copy = sys::ggml_dup_tensor(ctx, tensor);
            sys::ggml_set_name(copy, sys::ggml_get_name(tensor));
            tensor = sys::ggml_get_next_tensor(source, tensor);
        }
        let buffer = sys::ggml_backend_alloc_ctx_tensors(ctx, backend);
        if buffer.is_null() {
            sys::ggml_free(ctx);
            sys::ggml_backend_free(backend);
            return Err(Error::Ggml("device weight buffer"));
        }
        let mut src = sys::ggml_get_first_tensor(source);
        while !src.is_null() {
            let dst = sys::ggml_get_tensor(ctx, sys::ggml_get_name(src));
            if dst.is_null() {
                sys::ggml_backend_buffer_free(buffer);
                sys::ggml_free(ctx);
                sys::ggml_backend_free(backend);
                return Err(Error::Ggml("device weight lookup"));
            }
            sys::ggml_backend_tensor_set(dst, (*src).data, 0, sys::ggml_nbytes(src));
            src = sys::ggml_get_next_tensor(source, src);
        }
        eprintln!("[gigaam][load] upload_complete tensors={}", count);
        Ok(Some(Self { ctx, buffer, backend }))
    }
}
