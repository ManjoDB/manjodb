//! Which query a cursor belongs to (RFC-0002 §5.3).

use sha2::{Digest, Sha256};

use crate::lexer::{Kind, lex};

/// SHA-256 over the document's tokens as written, without comments and without
/// the `after` clause. Line breaks that end clauses count; layout does not.
///
/// The document should already parse.
pub fn fingerprint(source: &str) -> [u8; 32] {
    let mut hasher = Sha256::new();
    let mut tokens = lex(source).into_iter();
    // Held back, so that line breaks at the end do not count.
    let mut breaks = 0;
    while let Some(token) = tokens.next() {
        match &token.kind {
            Kind::Newline => breaks += 1,
            Kind::End => break,
            // `after` is reserved, so it only starts the cursor clause.
            Kind::Word(word) if word == "after" => {
                tokens.next();
            }
            _ => {
                for _ in 0..breaks {
                    hasher.update(1_u32.to_be_bytes());
                    hasher.update(b"\n");
                }
                breaks = 0;
                let text = &source[token.span.start..token.span.end];
                // The length keeps neighboring tokens apart.
                let length = u32::try_from(text.len()).unwrap_or(u32::MAX);
                hasher.update(length.to_be_bytes());
                hasher.update(text.as_bytes());
            }
        }
    }
    hasher.finalize().into()
}
