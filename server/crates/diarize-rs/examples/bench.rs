//! Time a diarizer GGUF (Sortformer or Nemotron) on a 16 kHz mono WAV and write its segments as JSON:
//!
//!     cargo run -p diarize-rs --release --example bench -- <model.gguf> <audio.wav> [out.json]

use std::time::Instant;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (model, wav) = (&args[1], &args[2]);
    let mut reader = hound::WavReader::open(wav).expect("wav");
    let spec = reader.spec();
    assert_eq!((spec.sample_rate, spec.channels), (16_000, 1), "16 kHz mono only");
    let samples: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => reader.samples::<f32>().map(Result::unwrap).collect(),
        hound::SampleFormat::Int => reader.samples::<i16>().map(|s| s.unwrap() as f32 / 32768.0).collect(),
    };
    let t = Instant::now();
    let mut diarizer = diarize_rs::Diarizer::new(model).expect("load");
    let load = t.elapsed().as_secs_f64();
    let t = Instant::now();
    let segments = diarizer.diarize(&samples, 16_000, 1).expect("diarize");
    let run = t.elapsed().as_secs_f64();
    let speakers: std::collections::BTreeSet<usize> = segments.iter().map(|s| s.speaker_id).collect();
    println!(
        "{:.0} s audio: load {load:.2} s, diarize {run:.2} s, {} segments, speakers {speakers:?}",
        samples.len() as f64 / 16_000.0,
        segments.len()
    );
    if let Some(out) = args.get(3) {
        let json: Vec<String> = segments
            .iter()
            .map(|s| {
                format!(
                    "{{\"start\":{:.2},\"end\":{:.2},\"speaker\":{}}}",
                    s.start, s.end, s.speaker_id
                )
            })
            .collect();
        std::fs::write(out, format!("[{}]", json.join(","))).expect("write");
    }
}
