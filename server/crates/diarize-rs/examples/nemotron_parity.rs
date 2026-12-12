//! Nemotron port against the PyTorch reference dumped by `target/diar/ref_dump.py`:
//!
//!     cargo run -p diarize-rs --release --example nemotron_parity -- <model.gguf> <ref dir> <tag>
//!
//! Reads `<tag>.pcm.f32`, `<tag>.mel.f32`, `<tag>.logits.f32`, `<tag>.json`; prints the mel and logit
//! differences, the share of frames x speakers whose decision (p > 0.5) differs, and the time taken. The
//! logits are compared twice: from our mel, and from the reference mel (the graph alone).

use std::time::Instant;

use diarize_rs::nemotron::NemotronDiarizer;

fn read(path: &str) -> Vec<f32> {
    let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("read {path}: {e}"));
    bytes
        .chunks_exact(4)
        .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .collect()
}

fn compare(name: &str, ours: &[f32], reference: &[f32], width: usize) {
    let rows = ours.len().min(reference.len()) / width;
    let (mut max, mut sum) = (0.0f32, 0.0f64);
    let mut flips = 0usize;
    for i in 0..rows * width {
        let delta = (ours[i] - reference[i]).abs();
        max = max.max(delta);
        sum += delta as f64;
        if (ours[i] > 0.0) != (reference[i] > 0.0) {
            flips += 1;
        }
    }
    println!(
        "{name}: {rows} rows (ours {}, ref {}), max |d| {max:.4}, mean |d| {:.5}, decision flips {flips} ({:.3} %)",
        ours.len() / width,
        reference.len() / width,
        sum / (rows * width) as f64,
        100.0 * flips as f64 / (rows * width) as f64
    );
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let [_, model, dir, tag] = args.as_slice() else {
        panic!("usage: nemotron_parity <model.gguf> <ref dir> <tag>");
    };
    let at = |ext: &str| format!("{dir}/{tag}.{ext}");
    let t = Instant::now();
    let diarizer = NemotronDiarizer::load(model.as_ref()).expect("load");
    println!("load {:.2} s", t.elapsed().as_secs_f64());

    let pcm = read(&at("pcm.f32"));
    let ref_mel = read(&at("mel.f32"));
    let ref_logits = read(&at("logits.f32"));

    let t = Instant::now();
    let mel = diarizer.features(&pcm);
    println!("mel {:.2} s", t.elapsed().as_secs_f64());
    // the reference keeps one masked frame more at the end; compare log-mels like logits, minus the decision
    let rows = mel.len() / 128;
    let max = (0..rows * 128).map(|i| (mel[i] - ref_mel[i]).abs()).fold(0.0f32, f32::max);
    println!("mel: {rows} frames, max |d| {max:.5}");

    let n_spk = diarizer.n_speakers();
    let t = Instant::now();
    let logits = diarizer.logits_from_features(&mel).expect("logits");
    println!("logits (our mel) {:.2} s", t.elapsed().as_secs_f64());
    compare("logits, our mel", &logits, &ref_logits, n_spk);
    let bytes: Vec<u8> = logits.iter().flat_map(|x| x.to_le_bytes()).collect();
    std::fs::write(at("ours.f32"), bytes).expect("write ours");

    let ref_rows = ref_mel.len() / 128;
    let logits = diarizer
        .logits_from_features(&ref_mel[..(ref_rows - 1) * 128])
        .expect("logits");
    compare("logits, reference mel", &logits, &ref_logits, n_spk);
}
