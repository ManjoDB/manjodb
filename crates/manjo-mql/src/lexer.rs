//! Source text to tokens.

use manjo_core::Float;

use crate::{Code, Span};

/// The longest identifier or quoted name, in bytes (RFC-0002 §7).
const NAME_BYTES: usize = 256;

#[derive(Clone, Debug)]
pub(crate) enum Kind {
    /// An identifier or keyword.
    Word(String),
    /// A name in backticks.
    Quoted(String),
    Parameter(String),
    String(String),
    Int(i64),
    Float(Float),
    Mark(&'static str),
    Newline,
    /// Text that is no token. Nothing is read after it, and the parser reports it
    /// only if it gets that far, so an earlier syntax error wins.
    Bad(Code, String),
    End,
}

#[derive(Clone, Debug)]
pub(crate) struct Token {
    pub kind: Kind,
    pub span: Span,
}

/// Longer marks come before their prefixes. `[`, `]`, and `-` are here so that
/// the parser can recognize Cypher patterns.
const MARKS: &[&str] = &[
    "!=", "<=", ">=", "=", "<", ">", ":", ".", ",", "(", ")", "[", "]", "-",
];

fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn starts_word(text: &str) -> bool {
    text.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
}

/// The tokens of a document, ending with [`Kind::End`].
///
/// Line breaks inside parentheses or right after a comma are not tokens, and
/// neither are blank lines.
pub(crate) fn lex(source: &str) -> Vec<Token> {
    let mut tokens: Vec<Token> = Vec::new();
    let mut at = if source.starts_with('\u{feff}') {
        '\u{feff}'.len_utf8()
    } else {
        0
    };
    let mut depth = 0_usize;
    while let Some(c) = source[at..].chars().next() {
        let start = at;
        let rest = &source[at..];
        match c {
            ' ' | '\t' => {
                at += 1;
                continue;
            }
            '#' => {
                at += rest.find(['\r', '\n']).unwrap_or(rest.len());
                continue;
            }
            '\n' | '\r' if c == '\n' || rest.starts_with("\r\n") => {
                at += if c == '\n' { 1 } else { 2 };
                let joined = depth > 0
                    || tokens
                        .last()
                        .is_none_or(|t| matches!(t.kind, Kind::Newline | Kind::Mark(",")));
                if !joined {
                    tokens.push(Token {
                        kind: Kind::Newline,
                        span: Span { start, end: at },
                    });
                }
                continue;
            }
            _ => {}
        }
        match token(rest, c) {
            Ok((kind, length)) => {
                at += length;
                match kind {
                    Kind::Mark("(") => depth += 1,
                    Kind::Mark(")") => depth = depth.saturating_sub(1),
                    _ => {}
                }
                tokens.push(Token {
                    kind,
                    span: Span { start, end: at },
                });
            }
            Err((code, message, length)) => {
                let span = Span {
                    start,
                    end: start + length,
                };
                tokens.push(Token {
                    kind: Kind::Bad(code, message),
                    span,
                });
                break;
            }
        }
    }
    let end = source.len();
    tokens.push(Token {
        kind: Kind::End,
        span: Span { start: end, end },
    });
    tokens
}

/// A token and its length in bytes, or an error and the length it covers.
type Lexed = Result<(Kind, usize), (Code, String, usize)>;

fn bad(message: impl Into<String>, length: usize) -> Lexed {
    Err((Code::BadToken, message.into(), length))
}

/// The token at the front of `rest`, whose first character is `first`.
fn token(rest: &str, first: char) -> Lexed {
    if starts_word(rest) {
        let length = rest.find(|c| !is_word(c)).unwrap_or(rest.len());
        return name(Kind::Word, rest[..length].to_owned(), length);
    }
    let negative = first == '-' && rest[1..].starts_with(|c: char| c.is_ascii_digit());
    if first.is_ascii_digit() || negative {
        return number(rest);
    }
    match first {
        '"' => string(rest),
        '`' => quoted(rest),
        '$' => {
            let word = &rest[1..];
            if !starts_word(word) {
                return bad("`$` starts a parameter name, such as `$id`", 1);
            }
            let length = word.find(|c| !is_word(c)).unwrap_or(word.len());
            name(Kind::Parameter, word[..length].to_owned(), length + 1)
        }
        _ => match MARKS.iter().find(|mark| rest.starts_with(**mark)) {
            Some(mark) => Ok((Kind::Mark(mark), mark.len())),
            None => bad(format!("unexpected character {first:?}"), first.len_utf8()),
        },
    }
}

fn name(kind: fn(String) -> Kind, text: String, length: usize) -> Lexed {
    if text.len() > NAME_BYTES {
        return Err((
            Code::LimitExceeded,
            format!("a name is at most {NAME_BYTES} bytes"),
            length,
        ));
    }
    Ok((kind(text), length))
}

/// The length of the digits at the front.
fn digits(text: &str) -> usize {
    text.find(|c: char| !c.is_ascii_digit())
        .unwrap_or(text.len())
}

fn number(rest: &str) -> Lexed {
    let mut length = usize::from(rest.starts_with('-'));
    length += digits(&rest[length..]);
    let mut float = false;
    if let Some(fraction) = rest[length..].strip_prefix('.') {
        let count = digits(fraction);
        if count > 0 {
            length += 1 + count;
            float = true;
        }
    }
    if let Some(exponent) = rest[length..].strip_prefix(['e', 'E']) {
        let sign = usize::from(exponent.starts_with(['+', '-']));
        let count = digits(&exponent[sign..]);
        if count > 0 {
            length += 1 + sign + count;
            float = true;
        }
    }
    // Anything that runs on, as in `1.` or `12ab`, makes the whole run bad.
    let tail = &rest[length..];
    let run = tail.find(|c| !is_word(c) && c != '.').unwrap_or(tail.len());
    if run > 0 {
        return bad("not a number", length + run);
    }
    let text = &rest[..length];
    if float {
        match text.parse().ok().and_then(Float::new) {
            Some(value) => Ok((Kind::Float(value), length)),
            None => bad("a float must be finite", length),
        }
    } else {
        match text.parse() {
            Ok(value) => Ok((Kind::Int(value), length)),
            Err(_) => bad("an integer must fit in 64 bits", length),
        }
    }
}

fn string(rest: &str) -> Lexed {
    let mut value = String::new();
    let mut chars = rest.char_indices().skip(1);
    while let Some((at, c)) = chars.next() {
        match c {
            '"' => return Ok((Kind::String(value), at + 1)),
            '\\' => match chars.next() {
                Some((_, '"')) => value.push('"'),
                Some((_, '\\')) => value.push('\\'),
                Some((_, 'n')) => value.push('\n'),
                Some((_, 't')) => value.push('\t'),
                Some((_, 'u')) => {
                    let Some((scalar, hex_length)) = unicode_escape(&rest[at + 2..]) else {
                        return bad(
                            r"`\u{…}` names one Unicode scalar value in 1 to 6 hex digits",
                            at + 2,
                        );
                    };
                    value.push(scalar);
                    // Skips the braces and digits, all one byte each.
                    chars.nth(hex_length + 1);
                }
                _ => {
                    return bad(
                        r#"the escapes are `\"`, `\\`, `\n`, `\t`, and `\u{…}`"#,
                        at + 1,
                    );
                }
            },
            c if c.is_control() => return bad("a string cannot hold a raw control character", at),
            c => value.push(c),
        }
    }
    bad("this string has no closing quote", rest.len())
}

/// The character named by `{hex}` at the front, and the number of hex digits.
fn unicode_escape(text: &str) -> Option<(char, usize)> {
    let (hex, _) = text.strip_prefix('{')?.split_once('}')?;
    // `from_str_radix` would take a sign, so the digits are checked first.
    if !(1..=6).contains(&hex.len()) || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let scalar = char::from_u32(u32::from_str_radix(hex, 16).ok()?)?;
    Some((scalar, hex.len()))
}

fn quoted(rest: &str) -> Lexed {
    let mut value = String::new();
    let mut chars = rest.char_indices().skip(1).peekable();
    while let Some((at, c)) = chars.next() {
        match c {
            '`' if chars.next_if(|(_, next)| *next == '`').is_some() => value.push('`'),
            '`' if value.is_empty() => return bad("a quoted name cannot be empty", at + 1),
            '`' => return name(Kind::Quoted, value, at + 1),
            c if c.is_control() => return bad("a name cannot hold a control character", at),
            c => value.push(c),
        }
    }
    bad("this name has no closing backtick", rest.len())
}
