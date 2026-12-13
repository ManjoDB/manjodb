//! Value encodings (RFC-0001 §4 and §7). Integers are big-endian.

use std::fmt;

use crate::{Float, Value};

const BOOL: u8 = 1;
const INT: u8 = 2;
const FLOAT: u8 = 3;
const STRING: u8 = 4;

const SIGN: u64 = 1 << 63;

/// Stored bytes that no encoder writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Corrupt;

impl fmt::Display for Corrupt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("corrupt data")
    }
}

impl std::error::Error for Corrupt {}

/// Appends the stored form: a kind tag, then the payload.
///
/// # Panics
///
/// If a string is 4 GiB or longer. Writers refuse strings long before that.
pub fn encode_value(value: &Value, out: &mut Vec<u8>) {
    match value {
        Value::Bool(b) => out.extend([BOOL, u8::from(*b)]),
        Value::Int(i) => {
            out.push(INT);
            out.extend(i.to_be_bytes());
        }
        Value::Float(f) => {
            out.push(FLOAT);
            out.extend(f.get().to_be_bytes());
        }
        Value::String(s) => {
            let length = u32::try_from(s.len()).expect("a stored string is under 4 GiB");
            out.push(STRING);
            out.extend(length.to_be_bytes());
            out.extend(s.as_bytes());
        }
    }
}

/// Reads one stored value from the front of `input` and moves past it.
///
/// Strict: only bytes that [`encode_value`] writes are accepted. After an
/// error, `input` is left partly read.
pub fn decode_value(input: &mut &[u8]) -> Result<Value, Corrupt> {
    let [tag] = take(input)?;
    match tag {
        BOOL => match take(input)? {
            [0] => Ok(Value::Bool(false)),
            [1] => Ok(Value::Bool(true)),
            _ => Err(Corrupt),
        },
        INT => Ok(Value::Int(i64::from_be_bytes(take(input)?))),
        FLOAT => {
            let bytes = take(input)?;
            Float::new(f64::from_be_bytes(bytes))
                // `new` turns −0.0 into +0.0, so changed bytes mean −0.0 was stored.
                .filter(|float| float.get().to_be_bytes() == bytes)
                .map(Value::Float)
                .ok_or(Corrupt)
        }
        STRING => {
            let length = u32::from_be_bytes(take(input)?);
            // Checked against what remains before anything is allocated.
            let length = usize::try_from(length).map_err(|_| Corrupt)?;
            let (text, rest) = input.split_at_checked(length).ok_or(Corrupt)?;
            *input = rest;
            let text = std::str::from_utf8(text).map_err(|_| Corrupt)?;
            Ok(Value::String(text.to_owned()))
        }
        _ => Err(Corrupt),
    }
}

fn take<const N: usize>(input: &mut &[u8]) -> Result<[u8; N], Corrupt> {
    let (head, rest) = input.split_first_chunk::<N>().ok_or(Corrupt)?;
    *input = rest;
    Ok(*head)
}

/// Appends the form used in index keys, whose byte order is the value order.
///
/// It has no tag, because one index covers one kind.
pub fn encode_ordered(value: &Value, out: &mut Vec<u8>) {
    match value {
        Value::Bool(b) => out.push(u8::from(*b)),
        // Flipping the sign bit puts negative numbers first.
        Value::Int(i) => out.extend((i.cast_unsigned() ^ SIGN).to_be_bytes()),
        Value::Float(f) => {
            let bits = f.get().to_bits();
            // Negative floats sort backwards by their bits, so invert them all.
            let key = if bits & SIGN == 0 { bits | SIGN } else { !bits };
            out.extend(key.to_be_bytes());
        }
        Value::String(s) => {
            for byte in s.bytes() {
                out.push(byte);
                if byte == 0 {
                    out.push(0xff);
                }
            }
            out.extend([0, 0]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Float, Value};
    use proptest::prelude::*;

    fn int(i: i64) -> Value {
        Value::Int(i)
    }
    fn float(f: f64) -> Value {
        Value::Float(Float::new(f).unwrap())
    }
    fn text(s: &str) -> Value {
        Value::String(s.to_owned())
    }
    fn stored(value: &Value) -> Vec<u8> {
        let mut out = Vec::new();
        encode_value(value, &mut out);
        out
    }
    fn ordered(value: &Value) -> Vec<u8> {
        let mut out = Vec::new();
        encode_ordered(value, &mut out);
        out
    }

    /// The property payloads in the RFC-0001 §8 examples.
    #[test]
    fn stored_values_match_the_rfc_examples() {
        assert_eq!(stored(&text("George")), b"\x04\0\0\0\x06George");
        assert_eq!(stored(&int(30)), [2, 0, 0, 0, 0, 0, 0, 0, 0x1e]);
        assert_eq!(stored(&int(2025)), [2, 0, 0, 0, 0, 0, 0, 0x07, 0xe9]);
        assert_eq!(stored(&Value::Bool(true)), [1, 1]);
        assert_eq!(stored(&float(-1.5)), [3, 0xbf, 0xf8, 0, 0, 0, 0, 0, 0]);
    }

    /// The ordered values of RFC-0001 §8.
    #[test]
    fn ordered_values_match_the_rfc_examples() {
        assert_eq!(
            ordered(&int(-1)),
            [0x7f, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff]
        );
        assert_eq!(
            ordered(&float(-1.5)),
            [0x40, 0x07, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff]
        );
        assert_eq!(ordered(&text("a\0")), [0x61, 0, 0xff, 0, 0]);
        assert_eq!(ordered(&text("George")), b"George\0\0");
        assert_eq!(ordered(&Value::Bool(false)), [0]);
    }

    #[test]
    fn decoding_takes_one_value_and_leaves_the_rest() {
        let mut bytes = &[1, 1, 2, 0xaa][..];
        assert_eq!(decode_value(&mut bytes), Ok(Value::Bool(true)));
        assert_eq!(bytes, [2, 0xaa]);
    }

    #[test]
    fn malformed_bytes_are_corrupt() {
        let bad: &[&[u8]] = &[
            b"",
            b"\x00",                     // unused tag
            b"\x05\x00",                 // unused tag
            b"\x01",                     // truncated
            b"\x01\x02",                 // not a Boolean
            b"\x02\0\0\0",               // truncated
            b"\x03\x7f\xf0\0\0\0\0\0\0", // infinity
            b"\x03\x7f\xf8\0\0\0\0\0\0", // NaN
            b"\x03\x80\0\0\0\0\0\0\0",   // −0.0
            b"\x04\xff\xff\xff\xffx",    // length past the end
            b"\x04\0\0\0\x01\xff",       // not UTF-8
        ];
        for bytes in bad {
            assert_eq!(decode_value(&mut &bytes[..]), Err(Corrupt), "{bytes:?}");
        }
    }

    fn a_float() -> impl Strategy<Value = Value> {
        any::<f64>().prop_filter_map("finite", |f| Float::new(f).map(Value::Float))
    }
    /// Includes NUL, which the ordered form has to escape.
    fn a_string() -> impl Strategy<Value = Value> {
        prop_oneof!["[\\x00-\\x02a]{0,4}", any::<String>()].prop_map(Value::String)
    }
    fn a_value() -> impl Strategy<Value = Value> {
        prop_oneof![
            any::<bool>().prop_map(Value::Bool),
            any::<i64>().prop_map(Value::Int),
            a_float(),
            a_string(),
        ]
    }
    /// Two values of one kind, since an index covers one kind.
    fn a_pair() -> impl Strategy<Value = (Value, Value)> {
        prop_oneof![
            (any::<i64>(), any::<i64>()).prop_map(|(a, b)| (Value::Int(a), Value::Int(b))),
            (a_float(), a_float()),
            (a_string(), a_string()),
        ]
    }
    fn order_within_a_kind(a: &Value, b: &Value) -> std::cmp::Ordering {
        match (a, b) {
            (Value::Int(a), Value::Int(b)) => a.cmp(b),
            (Value::Float(a), Value::Float(b)) => a.cmp(b),
            (Value::String(a), Value::String(b)) => a.cmp(b),
            _ => unreachable!("a_pair gives one kind"),
        }
    }

    proptest! {
        #[test]
        fn a_stored_value_round_trips(value in a_value()) {
            let bytes = stored(&value);
            let mut rest = &bytes[..];
            prop_assert_eq!(decode_value(&mut rest), Ok(value));
            prop_assert!(rest.is_empty());
        }

        #[test]
        fn ordered_bytes_sort_like_their_values((a, b) in a_pair()) {
            prop_assert_eq!(ordered(&a).cmp(&ordered(&b)), order_within_a_kind(&a, &b));
        }

        #[test]
        fn arbitrary_bytes_never_panic_and_accepted_ones_are_canonical(
            bytes in proptest::collection::vec(any::<u8>(), 0..24),
            tag in 0u8..6,
        ) {
            let mut input = vec![tag];
            input.extend(bytes);
            let mut rest = &input[..];
            if let Ok(value) = decode_value(&mut rest) {
                prop_assert_eq!(stored(&value), &input[..input.len() - rest.len()]);
            }
        }
    }
}
