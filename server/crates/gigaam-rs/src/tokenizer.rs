/// SentencePiece pieces; decoding only.
#[derive(Debug, Clone)]
pub struct Tokenizer {
    pieces: Vec<String>,
}

impl Tokenizer {
    pub(crate) fn new(pieces: Vec<String>) -> Self {
        Self { pieces }
    }

    pub fn len(&self) -> usize {
        self.pieces.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pieces.is_empty()
    }

    pub fn piece(&self, id: u32) -> &str {
        self.pieces.get(id as usize).map_or("", String::as_str)
    }

    pub fn starts_word(&self, id: u32) -> bool {
        self.piece(id).starts_with('▁')
    }

    pub fn decode(&self, ids: impl IntoIterator<Item = u32>) -> String {
        let mut bytes = Vec::new();
        for id in ids {
            let piece = self.piece(id);
            if let Some(byte) = byte_piece(piece) {
                bytes.push(byte);
            } else if !matches!(piece, "<unk>" | "<s>" | "</s>" | "<pad>") {
                bytes.extend_from_slice(piece.replace('▁', " ").as_bytes());
            }
        }
        String::from_utf8_lossy(&bytes).trim().to_owned()
    }
}

fn byte_piece(piece: &str) -> Option<u8> {
    let hex = piece.strip_prefix("<0x")?.strip_suffix('>')?;
    u8::from_str_radix(hex, 16).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_words_and_byte_pieces() {
        let pieces = ["<unk>", "▁при", "вет", "<0xD0>", "<0x96>"].map(str::to_owned).to_vec();
        assert_eq!(Tokenizer::new(pieces).decode([1, 2, 0, 3, 4]), "приветЖ");
    }
}
