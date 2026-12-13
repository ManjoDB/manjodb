//! Values on the wire (RFC-0005 §2): JSON that loses no precision and guesses no kind.

use std::fmt;

use serde_json::{Value as Json, json};

use crate::{Float, Value};

/// The largest integer every JSON reader holds exactly, 2^53 − 1.
const SAFE: i64 = (1 << 53) - 1;

/// JSON that is not a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvalidValue;

impl fmt::Display for InvalidValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("not a value")
    }
}

impl std::error::Error for InvalidValue {}

/// Reads a value. `null` is refused: a caller that allows it checks first.
///
/// `serde_json` reads `-0` as a float, so it is refused like `-0.0`.
///
/// # Errors
///
/// For `null`, an array, an untagged fraction or unsafe integer, or an object
/// that is not exactly one `$int` or `$float`.
pub fn value_from_json(json: &Json) -> Result<Value, InvalidValue> {
    match json {
        Json::Bool(b) => Ok(Value::Bool(*b)),
        Json::String(s) => Ok(Value::String(s.clone())),
        Json::Number(n) => n
            .as_i64()
            .filter(|int| (-SAFE..=SAFE).contains(int))
            .map(Value::Int)
            .ok_or(InvalidValue),
        Json::Object(object) if object.len() == 1 => {
            let (tag, text) = object.iter().next().ok_or(InvalidValue)?;
            let text = text.as_str().ok_or(InvalidValue)?;
            match tag.as_str() {
                "$int" => int_from_text(text).map(Value::Int),
                "$float" => float_from_text(text).map(Value::Float),
                _ => Err(InvalidValue),
            }
        }
        _ => Err(InvalidValue),
    }
}

/// `-?(0|[1-9][0-9]*)` inside the signed 64-bit range.
fn int_from_text(text: &str) -> Result<i64, InvalidValue> {
    let digits = text.strip_prefix('-').unwrap_or(text);
    let leading_zero = digits.len() > 1 && digits.starts_with('0');
    if digits.is_empty() || leading_zero || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(InvalidValue);
    }
    text.parse().map_err(|_| InvalidValue)
}

/// A finite number in decimal or exponent form.
fn float_from_text(text: &str) -> Result<Float, InvalidValue> {
    // Rust's parser also reads `inf` and `nan`.
    if !text
        .bytes()
        .all(|b| b.is_ascii_digit() || b"+-.eE".contains(&b))
    {
        return Err(InvalidValue);
    }
    text.parse().ok().and_then(Float::new).ok_or(InvalidValue)
}

/// The form the server writes.
pub fn value_to_json(value: &Value) -> Json {
    match value {
        Value::Bool(b) => json!(b),
        Value::String(s) => json!(s),
        Value::Int(i) if (-SAFE..=SAFE).contains(i) => json!(i),
        Value::Int(i) => json!({"$int": i.to_string()}),
        Value::Float(f) => json!({"$float": float_text(f.get())}),
    }
}

/// A finite number as ECMAScript converts it to a string, with `.0` added when
/// it has neither a point nor an exponent.
fn float_text(number: f64) -> String {
    if number == 0.0 {
        return "0.0".to_owned();
    }
    let sign = if number < 0.0 { "-" } else { "" };
    // Rust's exponent form has the shortest digits that round-trip.
    let scientific = format!("{:e}", number.abs());
    let (mantissa, exponent) = scientific.split_once('e').unwrap_or((&scientific, "0"));
    let digits = mantissa.replace('.', "");
    // The number is 0.d₁d₂… × 10^point.
    let point: i32 = exponent.parse::<i32>().unwrap_or(0) + 1;
    let count = i32::try_from(digits.len()).unwrap_or(i32::MAX);
    let zeros = |n: i32| "0".repeat(usize::try_from(n).unwrap_or(0));
    let body = if (count..=21).contains(&point) {
        format!("{digits}{}.0", zeros(point - count))
    } else if (1..count).contains(&point) && point <= 21 {
        let (whole, fraction) = digits.split_at(usize::try_from(point).unwrap_or(0));
        format!("{whole}.{fraction}")
    } else if (-5..=0).contains(&point) {
        format!("0.{}{digits}", zeros(-point))
    } else {
        let (first, rest) = digits.split_at(1);
        let dot = if rest.is_empty() { "" } else { "." };
        format!("{first}{dot}{rest}e{:+}", point - 1)
    };
    format!("{sign}{body}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Float, Value, parse_strict};
    use proptest::prelude::*;
    use serde_json::{Value as Json, json};

    fn conformance() -> Json {
        let text = include_str!("../../../spec/conformance/values.json");
        serde_json::from_str(text).unwrap()
    }

    /// The kind and canonical spelling the conformance file records.
    fn described(value: &Value) -> (&'static str, String) {
        match value {
            Value::Bool(b) => ("boolean", b.to_string()),
            Value::Int(i) => ("int", i.to_string()),
            Value::Float(f) => ("float", float_text(f.get())),
            Value::String(s) => ("string", s.clone()),
        }
    }

    #[test]
    fn the_conformance_values_decode_or_are_refused() {
        let cases = conformance();
        for case in cases["accept"].as_array().unwrap() {
            let json = parse_strict(case["json"].as_str().unwrap()).unwrap();
            let value = value_from_json(&json).unwrap_or_else(|_| panic!("{case}"));
            let (kind, text) = described(&value);
            assert_eq!(
                (Some(kind), Some(text.as_str())),
                (case["kind"].as_str(), case["value"].as_str()),
                "{case}"
            );
        }
        for case in cases["reject"].as_array().unwrap() {
            let json = parse_strict(case["json"].as_str().unwrap()).unwrap();
            assert_eq!(value_from_json(&json), Err(InvalidValue), "{case}");
        }
    }

    #[test]
    fn ints_are_tagged_only_beyond_the_safe_range() {
        const SAFE: i64 = (1 << 53) - 1;
        assert_eq!(value_to_json(&Value::Int(SAFE)), json!(SAFE));
        assert_eq!(value_to_json(&Value::Int(-SAFE)), json!(-SAFE));
        assert_eq!(
            value_to_json(&Value::Int(SAFE + 1)),
            json!({"$int": "9007199254740992"})
        );
    }

    /// The forms ECMAScript gives, with `.0` added to whole numbers.
    #[test]
    fn floats_are_spelled_as_ecmascript_spells_them() {
        for (number, text) in [
            (1.0, "1.0"),
            (0.1, "0.1"),
            (-2.5, "-2.5"),
            (100.0, "100.0"),
            (123456.789, "123456.789"),
            (1e20, "100000000000000000000.0"),
            (1e21, "1e+21"),
            (1.5e300, "1.5e+300"),
            (0.000001, "0.000001"),
            (1e-7, "1e-7"),
            (-1.25e-10, "-1.25e-10"),
            (0.0, "0.0"),
        ] {
            assert_eq!(float_text(number), text);
        }
    }

    proptest! {
        #[test]
        fn every_value_round_trips_through_json(value in prop_oneof![
            any::<bool>().prop_map(Value::Bool),
            any::<i64>().prop_map(Value::Int),
            any::<f64>().prop_filter_map("finite", |f| Float::new(f).map(Value::Float)),
            any::<String>().prop_map(Value::String),
        ]) {
            let text = value_to_json(&value).to_string();
            prop_assert_eq!(value_from_json(&parse_strict(&text).unwrap()), Ok(value));
        }
    }
}
