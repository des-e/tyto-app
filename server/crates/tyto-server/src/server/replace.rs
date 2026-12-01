//! The user's dictionary: a word and the ways a recognizer writes it down instead.
//! Works on finished text, so it does not depend on the model.

use serde::Deserialize;
use whisper_rs::TranscribeResult;

#[derive(Debug, Deserialize)]
struct Entry {
    word: String,
    heard: Vec<String>,
}

/// Phrases to look for and what to write instead, the longest phrase first.
#[derive(Debug, Default)]
pub(super) struct Replacements(Vec<(Vec<String>, String)>);

impl Replacements {
    pub fn parse(json: Option<&str>) -> serde_json::Result<Self> {
        let entries: Vec<Entry> = json.map_or_else(|| Ok(Vec::new()), serde_json::from_str)?;
        let mut rules: Vec<_> = entries
            .iter()
            .flat_map(|entry| entry.heard.iter().map(|heard| (heard, entry.word.trim())))
            .filter(|(_, word)| !word.is_empty())
            .map(|(heard, word)| {
                let phrase = words(heard).iter().map(|&(start, end)| fold(&heard[start..end])).collect();
                (phrase, word.to_owned())
            })
            .filter(|(phrase, _): &(Vec<String>, _)| !phrase.is_empty())
            .collect();
        rules.sort_by_key(|(phrase, _)| std::cmp::Reverse(phrase.len()));
        Ok(Self(rules))
    }

    /// Whole words only; letter case, «ё» and a hyphen instead of a space make no difference.
    pub fn apply(&self, text: &str) -> String {
        if self.0.is_empty() {
            return text.to_owned();
        }
        let spans = words(text);
        let folded: Vec<_> = spans.iter().map(|&(start, end)| fold(&text[start..end])).collect();
        let (mut out, mut copied, mut i) = (String::with_capacity(text.len()), 0, 0);
        while i < spans.len() {
            let found = self.0.iter().find(|(phrase, _)| {
                folded[i..].starts_with(phrase)
                    && spans[i..i + phrase.len()]
                        .windows(2)
                        .all(|pair| text[pair[0].1..pair[1].0].chars().all(|c| c.is_whitespace() || c == '-'))
            });
            let Some((phrase, word)) = found else {
                i += 1;
                continue;
            };
            out.push_str(&text[copied..spans[i].0]);
            out.push_str(word);
            i += phrase.len();
            copied = spans[i - 1].1;
        }
        out.push_str(&text[copied..]);
        out
    }

    pub fn apply_to(&self, result: &mut TranscribeResult) {
        for segment in &mut result.segments {
            segment.text = self.apply(&segment.text);
        }
    }
}

fn fold(word: &str) -> String {
    word.to_lowercase().replace('ё', "е")
}

/// Byte ranges of runs of letters and digits.
fn words(text: &str) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let mut start = None;
    for (at, c) in text.char_indices() {
        match (c.is_alphanumeric(), start) {
            (true, None) => start = Some(at),
            (false, Some(from)) => {
                spans.push((from, at));
                start = None;
            }
            _ => {}
        }
    }
    spans.extend(start.map(|from| (from, text.len())));
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply(text: &str) -> String {
        Replacements::parse(Some(
            r#"[{"word":"1С","heard":["один эс","один эску"]},{"word":"CRM","heard":["срм","сирэм"]},
                {"word":"Битрикс24","heard":["битрикс 24","битрикс"]},{"word":"Королёв","heard":["королев"]}]"#,
        ))
        .unwrap()
        .apply(text)
    }

    #[test]
    fn replaces_whole_phrases() {
        assert_eq!(apply(" Передача в один эску."), " Передача в 1С.");
        assert_eq!(apply("Один ЭС, СРМ и СиРЭМ-система"), "1С, CRM и CRM-система");
        assert_eq!(apply("один-эс один эс"), "1С 1С");
    }

    #[test]
    fn the_longest_phrase_wins() {
        assert_eq!(apply("битрикс 24 и битрикс"), "Битрикс24 и Битрикс24");
    }

    #[test]
    fn yo_is_e() {
        assert_eq!(apply("Королёв, КОРОЛЕВ"), "Королёв, Королёв");
    }

    #[test]
    fn leaves_the_rest_alone() {
        for text in ["один с ним", "один эсминец", "срмка", "один. Эс", "", " … "] {
            assert_eq!(apply(text), text);
        }
        assert_eq!(Replacements::parse(None).unwrap().apply("один эс"), "один эс");
        let empty = r#"[{"word":"","heard":["один"]},{"word":"1С","heard":["", "-"]}]"#;
        assert_eq!(Replacements::parse(Some(empty)).unwrap().apply("один - два"), "один - два");
        assert!(Replacements::parse(Some("один")).is_err());
    }
}
