//! Which query a cursor belongs to, and which request a receipt belongs to.

use std::collections::BTreeMap;

use manjo_core::{Value, encode_value};
use sha2::{Digest, Sha256};

use crate::bind::DEFAULT_TAKE;
use crate::lexer::{Kind, lex};

/// The version of the request fingerprint.
const SCHEME: u8 = 1;

/// SHA-256 over the document's tokens as written, without comments and without
/// the `after` clause. Line breaks that end clauses count; layout does not. Without
/// `take` it is that of the document with the usual one, because a cursor can only be
/// sent after a `take`.
///
/// The document should already parse.
pub fn fingerprint(source: &str) -> [u8; 32] {
    let mut hasher = Sha256::new();
    let mut tokens = tokens(source);
    let usual = DEFAULT_TAKE.to_string();
    if !tokens.windows(2).any(|pair| pair == ["\n", "take"]) {
        tokens.extend(["\n", "take", &usual]);
    }
    for token in tokens {
        add(&mut hasher, token.as_bytes());
    }
    hasher.finalize().into()
}

/// Which request a receipt belongs to (RFC-0004 §5.1): the profile, the
/// document's tokens, and the parameters in name order. `None` is a `null`.
pub fn request_fingerprint(source: &str, params: &BTreeMap<String, Option<Value>>) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update([SCHEME]);
    add(&mut hasher, b"mql.v0_1");
    let tokens = tokens(source);
    add_count(&mut hasher, tokens.len());
    for token in tokens {
        add(&mut hasher, token.as_bytes());
    }
    add_count(&mut hasher, params.len());
    for (name, value) in params {
        add(&mut hasher, name.as_bytes());
        match value {
            Some(value) => {
                let mut bytes = Vec::new();
                encode_value(value, &mut bytes);
                hasher.update(bytes);
            }
            // A tag that no value uses.
            None => hasher.update([0]),
        }
    }
    hasher.finalize().into()
}

/// Which request the receipt of a `sync` belongs to (RFC-0013 §2): its JSON, in which
/// the names of each object are in order.
pub fn sync_fingerprint(request: &serde_json::Value) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update([SCHEME]);
    add(&mut hasher, b"sync.v1");
    add(&mut hasher, request.to_string().as_bytes());
    hasher.finalize().into()
}

fn add_count(hasher: &mut Sha256, count: usize) {
    hasher.update(u32::try_from(count).unwrap_or(u32::MAX).to_be_bytes());
}

/// Appends a string after its length, which keeps neighbors apart.
fn add(hasher: &mut Sha256, bytes: &[u8]) {
    add_count(hasher, bytes.len());
    hasher.update(bytes);
}

/// The tokens as written, without comments and without the `after` clause.
/// Line breaks that end clauses count; layout does not.
fn tokens(source: &str) -> Vec<&str> {
    let mut found = Vec::new();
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
                found.extend(std::iter::repeat_n("\n", breaks));
                breaks = 0;
                found.push(&source[token.span.start..token.span.end]);
            }
        }
    }
    found
}
