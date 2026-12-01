//! Cutting recordings for the model, and its tokens into readable segments.

use crate::{Token, Tokenizer, Transcription};

/// A sentence without an end mark is cut at the next word after this long (15 s).
const MAX_SEGMENT_FRAMES: usize = 375;

/// GigaAM takes up to 25 s at once; pauses shorter than 300 ms stay inside a chunk.
pub fn vad_options() -> vad_rs::Options {
    vad_rs::Options {
        min_silence_ms: 300,
        speech_pad_ms: 150,
        max_chunk_ms: 22_000,
        overlap_ms: 1_000,
        ..vad_rs::Options::default()
    }
}

/// Keep the words starting in `[from, to)`. A word is kept or dropped whole, so
/// two overlapping chunks meet at a word boundary.
pub(crate) fn keep_words(tokens: Vec<Token>, tokenizer: &Tokenizer, from: usize, to: usize) -> Vec<Token> {
    let mut keep = true;
    let mut first = true;
    tokens
        .into_iter()
        .filter(|token| {
            if first || tokenizer.starts_word(token.id) {
                keep = (from..to).contains(&token.frame);
                first = false;
            }
            keep
        })
        .collect()
}

pub(crate) fn split_sentences(tokens: &[Token], tokenizer: &Tokenizer) -> Vec<Transcription> {
    let mut segments = Vec::new();
    let mut start = 0;
    for end in 1..=tokens.len() {
        // Only between words: the dots inside "0.2.1" or "Битрикс24.ру" end nothing.
        if end < tokens.len() && !tokenizer.starts_word(tokens[end].id) {
            continue;
        }
        let long = tokens[end - 1].frame - tokens[start].frame >= MAX_SEGMENT_FRAMES;
        let sentence = tokenizer.piece(tokens[end - 1].id).ends_with(['.', '?', '!', '…']);
        if end == tokens.len() || sentence || long {
            let text = tokenizer.decode(tokens[start..end].iter().map(|token| token.id));
            if !text.is_empty() {
                segments.push(Transcription {
                    text,
                    tokens: tokens[start..end].to_vec(),
                });
            }
            start = end;
        }
    }
    segments
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (Tokenizer, Vec<Token>) {
        let pieces = ["▁версия", "▁0", ".", "2", "▁да"].map(str::to_owned).to_vec();
        // версия 0.2. да
        let ids = [0, 1, 2, 3, 2, 4];
        let tokens = ids.iter().enumerate().map(|(i, &id)| Token { id, frame: i * 10 }).collect();
        (Tokenizer::new(pieces), tokens)
    }

    #[test]
    fn splits_between_words_only() {
        let (tokenizer, tokens) = setup();
        let texts: Vec<_> = split_sentences(&tokens, &tokenizer).into_iter().map(|s| s.text).collect();
        assert_eq!(texts, ["версия 0.2.", "да"]);
    }

    #[test]
    fn cuts_a_long_run_without_punctuation() {
        let (tokenizer, _) = setup();
        let tokens: Vec<_> = (0..100).map(|i| Token { id: 0, frame: i * 10 }).collect();
        assert_eq!(split_sentences(&tokens, &tokenizer).len(), 3);
    }

    #[test]
    fn overlap_keeps_whole_words() {
        let (tokenizer, tokens) = setup();
        // The cut at 25 falls inside "0.2.": it starts before, so it stays left.
        let left = keep_words(tokens.clone(), &tokenizer, 0, 25);
        let right = keep_words(tokens.clone(), &tokenizer, 25, usize::MAX);
        assert_eq!(left.len(), 5);
        assert_eq!([left, right].concat(), tokens);
    }
}
