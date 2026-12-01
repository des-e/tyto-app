//! `chunks <model.gguf> <vad.bin> <audio.wav>`: one `start<TAB>end<TAB>text` line (samples) per VAD chunk,
//! before overlaps are merged. For parity checks against the PyTorch model on the same chunks.
use gigaam_rs::{vad_options, Model};
use std::time::Instant;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [model, vad, audio] = args.as_slice() else {
        return Err("usage: chunks <model.gguf> <vad.bin> <audio.wav>".into());
    };
    let started = Instant::now();
    let model = Model::load(model, -1, false)?;
    let loaded = started.elapsed();
    let samples = hound::WavReader::open(audio)?
        .samples::<i16>()
        .map(|sample| sample.map(|value| value as f32 / 32768.0))
        .collect::<Result<Vec<_>, _>>()?;
    let started = Instant::now();
    let ranges = vad_rs::Vad::new(vad, vad_options())?.segments(&samples)?;
    let vad_time = started.elapsed();
    let started = Instant::now();
    for range in &ranges {
        let tokens = model.recognize(&samples[range.start_sample..range.end_sample])?;
        let text = model.tokenizer().decode(tokens.iter().map(|token| token.id));
        println!("{}\t{}\t{}", range.start_sample, range.end_sample, text);
    }
    eprintln!("load={loaded:?} vad={vad_time:?} recognize={:?}", started.elapsed());
    Ok(())
}
