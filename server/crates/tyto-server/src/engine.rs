use anyhow::{bail, Context as _};
use serde::Serialize;
use whisper_rs::{ContextOptions, Segment, StreamCallbacks, TranscribeOptions, TranscribeResult};

#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct EngineCapabilities {
    pub engine: String,
    pub requires_vad: bool,
    pub languages: Vec<String>,
    pub language_detection: bool,
    pub streaming: bool,
    pub translation: bool,
    pub timestamps: bool,
    pub text_prompts: bool,
}

// One engine lives at a time, so the size gap between variants costs nothing.
#[allow(clippy::large_enum_variant)]
pub enum Engine {
    Whisper(whisper_rs::Context),
    Nemotron {
        model: Box<nemotron_rs::Model>,
        vad: Option<(String, vad_rs::Vad)>,
    },
    GigaAm {
        model: Box<gigaam_rs::Model>,
        vad: Option<(String, vad_rs::Vad)>,
        /// Who speaks when, for the next transcription: GigaAM's sentences are cut where the speaker changes.
        turns: Vec<Turn>,
    },
    Parakeet {
        model: Box<parakeet_rs::Model>,
        vad: Option<(String, vad_rs::Vad)>,
    },
}

impl Engine {
    pub fn requires_vad(&self) -> bool {
        matches!(self, Self::Nemotron { .. } | Self::Parakeet { .. } | Self::GigaAm { .. })
    }

    pub fn load(path: &str, options: ContextOptions) -> anyhow::Result<Self> {
        if path.ends_with(".gguf") {
            if gigaam_rs::Model::metadata(path).is_ok() {
                return Ok(Self::GigaAm {
                    model: Box::new(gigaam_rs::Model::load(path, options.gpu_device, options.no_gpu)?),
                    vad: None,
                    turns: Vec::new(),
                });
            }
            if let Ok(info) = parakeet_rs::Model::metadata(path) {
                if info.architecture == "parakeet" && info.variant.contains("v3") {
                    return Ok(Self::Parakeet {
                        model: Box::new(parakeet_rs::Model::load(path)?),
                        vad: None,
                    });
                }
            }
            // A GGUF file is never a whisper model, so report why the GGUF
            // engines rejected it instead of handing it to whisper.cpp.
            let model =
                nemotron_rs::Model::load(path).context("GGUF file could not be loaded as GigaAM, Parakeet or Nemotron")?;
            return Ok(Self::Nemotron {
                model: Box::new(model),
                vad: None,
            });
        }
        Ok(Self::Whisper(whisper_rs::Context::new(path, options)?))
    }

    pub fn transcribe(&mut self, samples: &[f32], options: TranscribeOptions) -> anyhow::Result<TranscribeResult> {
        match self {
            Self::Whisper(context) => context.transcribe(samples, options).map_err(Into::into),
            Self::Nemotron { model, vad } => {
                if options.translate {
                    bail!("Nemotron does not support translation");
                }
                if options.prompt.is_some() {
                    bail!("Nemotron does not support text prompts");
                }
                let language = if options.detect_language {
                    "auto"
                } else {
                    options.language.as_deref().unwrap_or("en-US")
                };
                let vad_model_path = options
                    .vad_model_path
                    .as_deref()
                    .context("vad_model_path is required for Nemotron")?;
                if vad.as_ref().is_none_or(|(path, _)| path != vad_model_path) {
                    *vad = Some((
                        vad_model_path.to_string(),
                        vad_rs::Vad::new(vad_model_path, vad_rs::Options::default())?,
                    ));
                }
                let result = model
                    .transcribe(&mut vad.as_mut().unwrap().1, samples, language)
                    .context("Nemotron inference failed")?;
                Ok(TranscribeResult {
                    segments: result
                        .segments
                        .into_iter()
                        .filter(|segment| !segment.text.is_empty())
                        .map(|segment| Segment {
                            start: segment.tokens.first().map_or(0, |token| token.frame as i64 * 8),
                            end: segment.tokens.last().map_or(0, |token| (token.frame as i64 + 1) * 8),
                            text: segment.text,
                            no_speech_prob: 0.0,
                        })
                        .collect(),
                })
            }
            Self::Parakeet { model, vad } => {
                validate_parakeet_options(&options)?;
                let language = if options.detect_language {
                    "auto"
                } else {
                    options.language.as_deref().unwrap_or("en")
                };
                let vad = parakeet_vad(vad, options.vad_model_path.as_deref())?;
                let result = model
                    .transcribe(vad, samples, language)
                    .context("Parakeet inference failed")?;
                Ok(TranscribeResult {
                    segments: result.segments.iter().filter_map(parakeet_segment).collect(),
                })
            }
            Self::GigaAm { model, vad, turns } => {
                let language = gigaam_language(&options)?;
                let vad = gigaam_vad(vad, options.vad_model_path.as_deref())?;
                let result = model.transcribe(vad, samples, &language).context("GigaAM inference failed")?;
                let tokenizer = model.tokenizer();
                Ok(TranscribeResult {
                    segments: result
                        .segments
                        .iter()
                        .flat_map(|segment| gigaam_segments(segment, tokenizer, turns))
                        .collect(),
                })
            }
        }
    }

    pub fn transcribe_stream(
        &mut self,
        samples: &[f32],
        options: TranscribeOptions,
        callbacks: StreamCallbacks<'_>,
    ) -> anyhow::Result<TranscribeResult> {
        match self {
            Self::Whisper(context) => context.transcribe_stream(samples, options, callbacks).map_err(Into::into),
            Self::Nemotron { model, vad } => {
                if options.translate {
                    bail!("Nemotron does not support translation");
                }
                if options.prompt.is_some() {
                    bail!("Nemotron does not support text prompts");
                }
                let language = if options.detect_language {
                    "auto"
                } else {
                    options.language.as_deref().unwrap_or("en-US")
                };
                let vad_model_path = options
                    .vad_model_path
                    .as_deref()
                    .context("vad_model_path is required for Nemotron")?;
                if vad.as_ref().is_none_or(|(path, _)| path != vad_model_path) {
                    *vad = Some((
                        vad_model_path.to_string(),
                        vad_rs::Vad::new(vad_model_path, vad_rs::Options::default())?,
                    ));
                }
                let StreamCallbacks {
                    mut on_progress,
                    mut on_segment,
                    mut should_abort,
                } = callbacks;
                let result = model.transcribe_with(
                    &mut vad.as_mut().unwrap().1,
                    samples,
                    language,
                    || should_abort.as_mut().is_some_and(|callback| callback()),
                    |transcription| {
                        if let Some(callback) = on_segment.as_mut() {
                            if let Some(segment) = nemotron_segment(transcription) {
                                callback(segment);
                            }
                        }
                    },
                    |progress| {
                        if let Some(callback) = on_progress.as_mut() {
                            callback(progress);
                        }
                    },
                )?;
                Ok(TranscribeResult {
                    segments: result.segments.iter().filter_map(nemotron_segment).collect(),
                })
            }
            Self::Parakeet { model, vad } => {
                validate_parakeet_options(&options)?;
                let language = if options.detect_language {
                    "auto"
                } else {
                    options.language.as_deref().unwrap_or("en")
                };
                let vad = parakeet_vad(vad, options.vad_model_path.as_deref())?;
                let StreamCallbacks {
                    mut on_progress,
                    mut on_segment,
                    mut should_abort,
                } = callbacks;
                let result = model
                    .transcribe_with(
                        vad,
                        samples,
                        language,
                        || should_abort.as_mut().is_some_and(|callback| callback()),
                        |transcription| {
                            if let (Some(callback), Some(segment)) = (on_segment.as_mut(), parakeet_segment(transcription)) {
                                callback(segment);
                            }
                        },
                        |progress| {
                            if let Some(callback) = on_progress.as_mut() {
                                callback(progress);
                            }
                        },
                    )
                    .context("Parakeet inference failed")?;
                Ok(TranscribeResult {
                    segments: result.segments.iter().filter_map(parakeet_segment).collect(),
                })
            }
            Self::GigaAm { model, vad, turns } => {
                let language = gigaam_language(&options)?;
                let vad = gigaam_vad(vad, options.vad_model_path.as_deref())?;
                let tokenizer = model.tokenizer().clone();
                let StreamCallbacks {
                    mut on_progress,
                    mut on_segment,
                    mut should_abort,
                } = callbacks;
                let result = model
                    .transcribe_with(
                        vad,
                        samples,
                        &language,
                        || should_abort.as_mut().is_some_and(|callback| callback()),
                        |transcription| {
                            if let Some(callback) = on_segment.as_mut() {
                                gigaam_segments(transcription, &tokenizer, turns)
                                    .into_iter()
                                    .for_each(&mut *callback);
                            }
                        },
                        |progress| {
                            if let Some(callback) = on_progress.as_mut() {
                                callback(progress);
                            }
                        },
                    )
                    .context("GigaAM inference failed")?;
                Ok(TranscribeResult {
                    segments: result
                        .segments
                        .iter()
                        .flat_map(|segment| gigaam_segments(segment, &tokenizer, turns))
                        .collect(),
                })
            }
        }
    }

    /// Speaker turns for the next transcription; the engines that cut their own segments ignore them.
    pub fn set_turns(&mut self, new: Vec<Turn>) {
        if let Self::GigaAm { turns, .. } = self {
            *turns = new;
        }
    }

    pub fn capabilities(&self) -> EngineCapabilities {
        match self {
            Self::Whisper(_) => whisper_capabilities(),
            Self::Nemotron { model, .. } => EngineCapabilities {
                engine: "nemotron".to_string(),
                requires_vad: true,
                languages: model.info().languages.clone(),
                language_detection: model.info().language_detection,
                streaming: false,
                translation: false,
                timestamps: true,
                text_prompts: false,
            },
            Self::GigaAm { model, .. } => gigaam_capabilities(model.info()),
            Self::Parakeet { model, .. } => EngineCapabilities {
                engine: "parakeet".to_string(),
                requires_vad: true,
                languages: model.info().languages.clone(),
                language_detection: model.info().language_detection,
                streaming: false,
                translation: false,
                timestamps: true,
                text_prompts: false,
            },
        }
    }
}

pub fn whisper_capabilities() -> EngineCapabilities {
    EngineCapabilities {
        engine: "whisper".to_string(),
        requires_vad: false,
        languages: whisper_rs::supported_languages(),
        language_detection: true,
        streaming: true,
        translation: true,
        timestamps: true,
        text_prompts: true,
    }
}

pub fn gigaam_capabilities(info: &gigaam_rs::ModelInfo) -> EngineCapabilities {
    EngineCapabilities {
        engine: "gigaam".to_string(),
        requires_vad: true,
        languages: info.languages.clone(),
        language_detection: info.language_detection,
        streaming: false,
        translation: false,
        timestamps: true,
        text_prompts: false,
    }
}

fn gigaam_language(options: &TranscribeOptions) -> anyhow::Result<String> {
    if options.translate {
        bail!("GigaAM does not support translation");
    }
    if options.prompt.is_some() {
        bail!("GigaAM does not support text prompts");
    }
    if options.detect_language {
        return Ok("auto".to_string());
    }
    Ok(options.language.clone().unwrap_or_else(|| "ru".to_string()))
}

fn gigaam_vad<'a>(cached: &'a mut Option<(String, vad_rs::Vad)>, path: Option<&str>) -> anyhow::Result<&'a mut vad_rs::Vad> {
    let path = path.context("vad_model_path is required for GigaAM")?;
    if cached.as_ref().is_none_or(|(cached_path, _)| cached_path != path) {
        *cached = Some((path.to_owned(), vad_rs::Vad::new(path, gigaam_rs::vad_options())?));
    }
    Ok(&mut cached.as_mut().expect("VAD initialized").1)
}

/// One speaker's stretch of the recording, in seconds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Turn {
    pub start: f64,
    pub end: f64,
    pub speaker: usize,
}

/// A silence this long inside a sentence starts a new segment, as a new speaker does.
const PAUSE_CENTISECONDS: i64 = 100;

/// A GigaAM sentence, cut where the speaker changes or the speech pauses. A speaker is given to a whole
/// segment, and a sentence runs up to 15 s, so an uncut one gives a short reply to whoever spoke around it.
fn gigaam_segments(transcription: &gigaam_rs::Transcription, tokenizer: &gigaam_rs::Tokenizer, turns: &[Turn]) -> Vec<Segment> {
    let centiseconds = |frame: usize| frame as i64 * gigaam_rs::FRAME_CENTISECONDS;
    let tokens = &transcription.tokens;
    let mut words: Vec<std::ops::Range<usize>> = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        match words.last_mut() {
            Some(word) if !tokenizer.starts_word(token.id) => word.end = index + 1,
            _ => words.push(index..index + 1),
        }
    }
    let speaker = |word: &std::ops::Range<usize>| {
        let middle = (centiseconds(tokens[word.start].frame) + centiseconds(tokens[word.end - 1].frame + 1)) as f64 / 200.0;
        turns
            .iter()
            .find(|turn| (turn.start..turn.end).contains(&middle))
            .map(|turn| turn.speaker)
    };
    let mut pieces: Vec<std::ops::Range<usize>> = Vec::new();
    let mut current = None;
    for word in &words {
        let who = speaker(word).or(current);
        let cut = pieces.last().is_some_and(|piece| {
            let pause = centiseconds(tokens[word.start].frame) - centiseconds(tokens[piece.end - 1].frame + 1);
            who != current || pause >= PAUSE_CENTISECONDS
        });
        match pieces.last_mut() {
            Some(piece) if !cut => piece.end = word.end,
            _ => pieces.push(word.clone()),
        }
        current = who;
    }
    pieces
        .into_iter()
        .map(|piece| Segment {
            start: centiseconds(tokens[piece.start].frame),
            end: centiseconds(tokens[piece.end - 1].frame + 1),
            // Plain text is the segments joined as they are, so each starts with a space, as Whisper's do.
            text: format!(" {}", tokenizer.decode(tokens[piece].iter().map(|token| token.id))),
            no_speech_prob: 0.0,
        })
        .filter(|segment| segment.text.trim() != "")
        .collect()
}

fn nemotron_segment(transcription: &nemotron_rs::Transcription) -> Option<Segment> {
    (!transcription.text.is_empty()).then(|| Segment {
        start: transcription.tokens.first().map_or(0, |token| token.frame as i64 * 8),
        end: transcription.tokens.last().map_or(0, |token| (token.frame as i64 + 1) * 8),
        text: transcription.text.clone(),
        no_speech_prob: 0.0,
    })
}

fn validate_parakeet_options(options: &TranscribeOptions) -> anyhow::Result<()> {
    if options.translate {
        bail!("Parakeet does not support translation");
    }
    if options.prompt.is_some() {
        bail!("Parakeet does not support text prompts");
    }
    Ok(())
}

fn parakeet_vad<'a>(cached: &'a mut Option<(String, vad_rs::Vad)>, path: Option<&str>) -> anyhow::Result<&'a mut vad_rs::Vad> {
    let path = path.context("vad_model_path is required for Parakeet")?;
    if cached.as_ref().is_none_or(|(cached_path, _)| cached_path != path) {
        *cached = Some((path.to_owned(), vad_rs::Vad::new(path, vad_rs::Options::default())?));
    }
    Ok(&mut cached.as_mut().expect("VAD initialized").1)
}

fn parakeet_segment(transcription: &parakeet_rs::Transcription) -> Option<Segment> {
    (!transcription.text.is_empty()).then(|| Segment {
        start: transcription.tokens.first().map_or(0, |token| token.frame as i64 * 8),
        end: transcription
            .tokens
            .last()
            .map_or(0, |token| (token.frame + token.duration_frames.max(1)) as i64 * 8),
        text: transcription.text.clone(),
        no_speech_prob: 0.0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Words "▁a", "▁b", "▁c", "▁d", one token each, at the given frames (40 ms each).
    fn sentence(frames: [usize; 4]) -> (gigaam_rs::Transcription, gigaam_rs::Tokenizer) {
        let tokenizer = gigaam_rs::Tokenizer::new(["▁a", "▁b", "▁c", "▁d."].map(String::from).to_vec());
        let tokens = frames
            .iter()
            .enumerate()
            .map(|(id, &frame)| gigaam_rs::Token { id: id as u32, frame })
            .collect();
        let text = tokenizer.decode(0..4);
        (gigaam_rs::Transcription { text, tokens }, tokenizer)
    }

    fn texts(segments: &[Segment]) -> Vec<(&str, i64, i64)> {
        segments.iter().map(|s| (s.text.as_str(), s.start, s.end)).collect()
    }

    #[test]
    fn one_speaker_and_no_pause_keep_the_sentence() {
        let (t, tok) = sentence([0, 5, 10, 15]);
        assert_eq!(texts(&gigaam_segments(&t, &tok, &[])), [(" a b c d.", 0, 64)]);
        let one = [Turn {
            start: 0.0,
            end: 9.0,
            speaker: 2,
        }];
        assert_eq!(gigaam_segments(&t, &tok, &one).len(), 1);
    }

    #[test]
    fn a_new_speaker_starts_a_segment() {
        let (t, tok) = sentence([0, 5, 30, 35]);
        let turns = [
            Turn {
                start: 0.0,
                end: 1.0,
                speaker: 0,
            },
            Turn {
                start: 1.0,
                end: 9.0,
                speaker: 1,
            },
        ];
        assert_eq!(
            texts(&gigaam_segments(&t, &tok, &turns)),
            [(" a b", 0, 24), (" c d.", 120, 144)]
        );
    }

    #[test]
    fn a_word_outside_every_turn_stays_with_the_one_before() {
        let (t, tok) = sentence([0, 5, 10, 15]);
        let turns = [Turn {
            start: 0.0,
            end: 0.3,
            speaker: 0,
        }];
        assert_eq!(gigaam_segments(&t, &tok, &turns).len(), 1);
    }

    #[test]
    fn a_pause_of_a_second_starts_a_segment() {
        let (t, tok) = sentence([0, 5, 31, 35]);
        assert_eq!(texts(&gigaam_segments(&t, &tok, &[])), [(" a b", 0, 24), (" c d.", 124, 144)]);
        let (t, tok) = sentence([0, 5, 29, 35]);
        assert_eq!(gigaam_segments(&t, &tok, &[]).len(), 1);
    }
}
