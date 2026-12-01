"""Convert ai-sage/GigaAM-v4 (RNN-T, MIT) to the GGUF gigaam-rs reads.

  python export.py <dir with model.safetensors, e2e_tokenizer.model, config.json> <out.gguf> [f16|q8_0]

Needs torch, safetensors, sentencepiece and gguf. The checkpoint's own code is never run.
Only the e2e head is kept (punctuation and capitals). Convolution kernels stay F16 and the
RNN-T head F32 whatever the type.
"""

import json
import sys
from pathlib import Path

import gguf
import torch
from safetensors.torch import load_file
from sentencepiece import SentencePieceProcessor

RENAME = [
    ("model.encoder.encoder_embed.", "pre."), ("convnext.depthwise_conv", "next.dw"), ("convnext.pointwise_conv", "next.pw"),
    ("model.encoder.encoder.encoders.", "enc."), (".layers.", "."), ("feed_forward", "ff"), ("self_attn.in_norm", "attn.norm"),
    ("self_attn.", "attn."), ("qk_in_proj", "qk"), ("vg_in_proj", "vg"), ("conv_module.", "conv."), ("depthwise_conv", "dw"),
    ("weighted_mean.weights", "mean"), ("in_proj", "in"), ("out_proj", "out"),
]


def main(source: Path, out: Path, kind: str) -> None:
    quant = {"f16": gguf.GGMLQuantizationType.F16, "q8_0": gguf.GGMLQuantizationType.Q8_0}[kind]
    state = load_file(source / "model.safetensors")
    cfg = json.loads((source / "config.json").read_text(encoding="utf-8"))["cfg"]["encoder"]
    assert cfg["activation"] == "SiLU" and cfg["causal_frontend"] and cfg["query_head_dim"] == cfg["value_head_dim"]
    numbers = {key: [int(n) for n in cfg[key].split(",")] for key in
               ("downsampling_factor", "encoder_dim", "num_encoder_layers", "num_heads", "query_head_dim", "conv_params")}
    sp = SentencePieceProcessor()
    sp.load(str(source / "e2e_tokenizer.model"))

    writer = gguf.GGUFWriter(str(out), "gigaam")
    writer.add_name("GigaAM v4 E2E RNNT")
    writer.add_license("mit")
    writer.add_url("https://huggingface.co/ai-sage/GigaAM-v4")
    writer.add_string("gigaam.variant", "v4_e2e_rnnt")
    for key, name in (("downsampling_factor", "joined"), ("encoder_dim", "dimension"), ("num_encoder_layers", "layers"),
                      ("num_heads", "heads"), ("query_head_dim", "head_dimension"), ("conv_params", "kernel")):
        writer.add_array(f"gigaam.encoder.{name}", numbers[key])
    writer.add_uint32("gigaam.predictor.hidden", 320)
    writer.add_array("tokenizer.ggml.tokens", [sp.id_to_piece(i) for i in range(len(sp))])

    def plain(name: str, tensor: torch.Tensor) -> None:
        writer.add_tensor(name, tensor.float().contiguous().numpy())

    def matrix(name: str, tensor: torch.Tensor) -> None:
        writer.add_tensor(name, gguf.quants.quantize(tensor.float().contiguous().numpy(), quant), raw_dtype=quant)

    head = "model.heads.e2e."
    plain("pred.embed", state[head + "decoder.embed.weight"])
    plain("pred.lstm.w_ih", state[head + "decoder.lstm.weight_ih_l0"])
    plain("pred.lstm.w_hh", state[head + "decoder.lstm.weight_hh_l0"])
    plain("pred.lstm.bias", state[head + "decoder.lstm.bias_ih_l0"] + state[head + "decoder.lstm.bias_hh_l0"])
    for part, name in (("enc", "enc"), ("pred", "pred"), ("joint_net.1", "out")):
        for suffix in ("weight", "bias"):
            plain(f"joint.{name}.{suffix}", state[f"{head}joint.{part}.{suffix}"])

    prefix = "model.encoder.encoder."
    plain("enc.out_norm", torch.stack([state[prefix + "out_norm.scale"].float(), state[prefix + "out_norm.eps"].float()]))
    for index in range(len(numbers["encoder_dim"])):
        stack = f"{prefix}encoders.{index}."
        plain(f"enc.{index}.scales", torch.cat([state[stack + "input_scale"].float(), state[stack + "residual_scales"].float()]))
        # OrthogonalLinear: one matrix, used forwards and transposed, with a fixed scale.
        proj = state[stack + "proj.weight"].float()
        proj = proj * (proj.shape[1] ** -0.5 / 0.3)
        matrix(f"enc.{index}.proj", proj)
        matrix(f"enc.{index}.unproj", proj.t())

    for key, tensor in state.items():
        if not key.startswith("model.encoder.") or "rope_bank" in key or "out_norm" in key:
            continue
        if key.endswith((".proj.weight", "_scale", "residual_scales")):
            continue
        name = key
        for old, new in RENAME:
            name = name.replace(old, new)
        if "pointwise_conv" in key and key.endswith("weight"):
            tensor = tensor[:, :, 0, 0]
        if tensor.dim() == 1:
            plain(name, tensor)
        elif tensor.dim() > 2:
            writer.add_tensor(name, tensor.float().contiguous().numpy().astype("float16"))
        else:
            matrix(name, tensor)

    writer.write_header_to_file()
    writer.write_kv_data_to_file()
    writer.write_tensors_to_file()
    writer.close()


if __name__ == "__main__":
    main(Path(sys.argv[1]), Path(sys.argv[2]), sys.argv[3] if len(sys.argv) > 3 else "f16")
