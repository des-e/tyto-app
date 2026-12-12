"""Nemotron 3 Diarization (Hugging Face safetensors) -> GGUF for diarize-rs.

    python convert_nemotron.py <snapshot dir> <out.gguf> [--outtype f32|q8_0]

The snapshot is `nvidia/Nemotron-3-Diarization` (OpenMDW-1.1): `config.json`,
`processor_config.json`, `model.safetensors`. Needs numpy, safetensors and gguf. The mel
filterbank is shipped in the file, computed as transformers' `mel_filter_bank(norm="slaney",
mel_scale="slaney", dtype=float32)` computes it, so the Rust side multiplies by exactly the bank
the reference feature extractor uses.

Tensor names are short and flat; `nemotron/weights.rs` is the reader. Linear
weights keep PyTorch's [out, in], which GGUF stores as ggml ne = [in, out], the
layout ggml_mul_mat wants. The upsampler's Conv1d(192, 1536, k=3) is split into
three [1536, 192] matrices, one per tap, so the graph runs it as three matmuls.
"""
import argparse
import json
from pathlib import Path

import gguf
import numpy as np
from safetensors.numpy import load_file

ARCH = "nemotron3_diarization"


def slaney_filterbank(n_bins, n_mels, sample_rate):
    """transformers.audio_utils.mel_filter_bank(n_bins, n_mels, 0, sample_rate / 2, sample_rate, norm="slaney",
    mel_scale="slaney", dtype=np.float32), step for step: float64 triangles cast to float32, then the area
    normalization."""

    def to_mel(hz):
        mel = 3.0 * hz / 200.0
        log = hz >= 1000.0
        mel[log] = 15.0 + np.log(hz[log] / 1000.0) * (27.0 / np.log(6.4))
        return mel

    def to_hz(mel):
        hz = 200.0 * mel / 3.0
        log = mel >= 15.0
        hz[log] = 1000.0 * np.exp(np.log(6.4) / 27.0 * (mel[log] - 15.0))
        return hz

    edges = to_mel(np.array([0.0, sample_rate / 2]))
    filter_freqs = to_hz(np.linspace(edges[0], edges[1], n_mels + 2))
    fft_freqs = np.linspace(0, sample_rate // 2, n_bins)
    filter_diff = np.diff(filter_freqs)
    slopes = np.expand_dims(filter_freqs, 0) - np.expand_dims(fft_freqs, 1)
    down = -slopes[:, :-2] / filter_diff[:-1]
    up = slopes[:, 2:] / filter_diff[1:]
    bank = np.maximum(np.zeros(1), np.minimum(down, up)).astype(np.float32, copy=False)
    bank *= np.expand_dims(2.0 / (filter_freqs[2 : n_mels + 2] - filter_freqs[:n_mels]), 0)
    return bank


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("snapshot", type=Path)
    ap.add_argument("out", type=Path)
    ap.add_argument("--outtype", choices=["f32", "q8_0"], default="q8_0")
    args = ap.parse_args()

    config = json.loads((args.snapshot / "config.json").read_text())
    processor = json.loads((args.snapshot / "processor_config.json").read_text())
    audio, head, stream = config["audio_config"], config["head_config"], config["streaming_config"]
    fe = processor["feature_extractor"]
    sd = load_file(args.snapshot / "model.safetensors")

    w = gguf.GGUFWriter(str(args.out), ARCH)
    w.add_name("Nemotron-3-Diarization")
    w.add_license("OpenMDW-1.1")
    w.add_file_type(gguf.LlamaFileType.MOSTLY_Q8_0 if args.outtype == "q8_0" else gguf.LlamaFileType.ALL_F32)
    u32 = lambda k, v: w.add_uint32(f"{ARCH}.{k}", int(v))
    f32 = lambda k, v: w.add_float32(f"{ARCH}.{k}", float(v))
    u32("d_model", audio["hidden_size"])
    u32("n_layers", audio["num_hidden_layers"])
    u32("n_heads", audio["num_attention_heads"])
    u32("d_ff", audio["intermediate_size"])
    u32("n_mels", audio["num_mel_bins"])
    u32("subsampling", audio["subsampling_factor"])
    f32("rope_theta", audio["rope_parameters"]["rope_theta"])
    u32("head_hidden", head["hidden_size"])
    u32("n_speakers", head["num_speakers"])
    # offline geometry (what a whole recording is chunked with) and the speaker-cache policy
    u32("chunk_length", config["chunk_length"])
    u32("chunk_left_context", config.get("chunk_left_context", 0))
    u32("chunk_right_context", config["chunk_right_context"])
    u32("fifo_length", config["fifo_length"])
    u32("spkcache_update_period", config["speaker_cache_update_period"])
    u32("spkcache_length", stream["speaker_cache_length"])
    u32("spkcache_silence_frames", stream["speaker_cache_silence_frames_per_speaker"])
    f32("pred_score_threshold", stream["prediction_score_threshold"])
    f32("latest_frames_score_boost", stream["latest_frames_score_boost"])
    f32("strong_boost_rate", stream["strong_boost_rate"])
    f32("weak_boost_rate", stream["weak_boost_rate"])
    f32("min_positive_scores_rate", stream["min_positive_scores_rate"])
    u32("sample_rate", fe["sampling_rate"])
    u32("n_fft", fe["n_fft"])
    u32("win_length", fe["win_length"])
    u32("hop_length", fe["hop_length"])
    f32("preemphasis", fe["preemphasis"])

    def put(name, array, quantize=False):
        array = np.ascontiguousarray(array, dtype=np.float32)
        if quantize and args.outtype == "q8_0" and array.ndim == 2 and array.shape[1] % 32 == 0:
            data = gguf.quants.quantize(array, gguf.GGMLQuantizationType.Q8_0)
            w.add_tensor(name, data, raw_dtype=gguf.GGMLQuantizationType.Q8_0)
        else:
            w.add_tensor(name, array)

    t = "model.audio_tower."
    put("embed.w", sd[t + "embedder.projection.weight"], True)
    put("in_norm.w", sd[t + "input_layer_norm.weight"])
    put("in_norm.b", sd[t + "input_layer_norm.bias"])
    for i in range(audio["num_hidden_layers"]):
        p, q = f"{t}layers.{i}.", f"blk.{i}."
        put(q + "ln1.w", sd[p + "layer_norm1.weight"])
        put(q + "ln1.b", sd[p + "layer_norm1.bias"])
        for x in "qkvo":
            put(q + f"{x}.w", sd[p + f"self_attn.{x}_proj.weight"], True)
        put(q + "o.b", sd[p + "self_attn.o_proj.bias"])
        put(q + "ln2.w", sd[p + "layer_norm2.weight"])
        put(q + "ln2.b", sd[p + "layer_norm2.bias"])
        for x in ("fc1", "fc2"):
            put(q + f"{x}.w", sd[p + f"mlp.{x}.weight"], True)
            put(q + f"{x}.b", sd[p + f"mlp.{x}.bias"])
    put("out_norm.w", sd[t + "layer_norm.weight"])
    put("out_norm.b", sd[t + "layer_norm.bias"])
    put("proj.w", sd["model.proj.weight"], True)
    put("proj.b", sd["model.proj.bias"])
    conv = sd["model.upsampler.conv.weight"]  # [out, in, 3]
    for tap in range(3):
        put(f"up.w{tap}", conv[:, :, tap], True)
    put("up.b", sd["model.upsampler.conv.bias"])
    put("cls.dense.w", sd["classifier.dense.weight"], True)
    put("cls.dense.b", sd["classifier.dense.bias"])
    put("cls.out.w", sd["classifier.out_proj.weight"])
    put("cls.out.b", sd["classifier.out_proj.bias"])
    put("silence", sd["silence_embeds"])

    fb = slaney_filterbank(fe["n_fft"] // 2 + 1, fe["feature_size"], fe["sampling_rate"])  # [freq_bins, n_mels]
    put("preprocessor.fb", fb.T)  # [n_mels, freq_bins] row-major

    w.write_header_to_file()
    w.write_kv_data_to_file()
    w.write_tensors_to_file()
    w.close()


if __name__ == "__main__":
    main()
