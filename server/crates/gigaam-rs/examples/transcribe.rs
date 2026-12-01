//! `transcribe <model.gguf> <vad.bin> <audio.wav>`: one `start<TAB>end<TAB>text` line (centiseconds) per segment.
use gigaam_rs::{vad_options, Model, FRAME_CENTISECONDS};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [model, vad, audio] = args.as_slice() else {
        return Err("usage: transcribe <model.gguf> <vad.bin> <audio.wav>".into());
    };
    let model = Model::load(model, -1, false)?;
    let mut vad = vad_rs::Vad::new(vad, vad_options())?;
    let mut reader = hound::WavReader::open(audio)?;
    if reader.spec().sample_rate != 16_000 || reader.spec().channels != 1 {
        return Err("audio must be 16 kHz mono".into());
    }
    let samples = reader
        .samples::<i16>()
        .map(|sample| sample.map(|value| value as f32 / 32768.0))
        .collect::<Result<Vec<_>, _>>()?;
    for segment in model.transcribe(&mut vad, &samples, "ru")?.segments {
        let first = segment.tokens.first().map_or(0, |token| token.frame as i64);
        let last = segment.tokens.last().map_or(0, |token| token.frame as i64 + 1);
        println!(
            "{}\t{}\t{}",
            first * FRAME_CENTISECONDS,
            last * FRAME_CENTISECONDS,
            segment.text
        );
    }
    Ok(())
}
