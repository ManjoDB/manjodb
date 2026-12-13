//! The four value kinds (plan §6.4). There is no null: a property is missing instead.

use std::cmp::Ordering;

/// A property or parameter value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    /// `true` or `false`.
    Bool(bool),
    /// A signed 64-bit integer.
    Int(i64),
    /// A finite binary64 number.
    Float(Float),
    /// UTF-8 text, kept byte for byte.
    String(String),
}

/// A finite `f64` with one zero, so that equality and order are total.
#[derive(Clone, Copy, Debug)]
pub struct Float(f64);

impl Float {
    /// `None` for NaN and the infinities. −0.0 becomes +0.0.
    pub fn new(value: f64) -> Option<Self> {
        // Adding +0.0 turns −0.0 into +0.0 and changes nothing else.
        value.is_finite().then_some(Self(value + 0.0))
    }

    /// The number.
    pub fn get(self) -> f64 {
        self.0
    }
}

impl Ord for Float {
    fn cmp(&self, other: &Self) -> Ordering {
        // With no NaN and one zero, the IEEE total order is the numeric order.
        self.0.total_cmp(&other.0)
    }
}

impl PartialOrd for Float {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Float {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for Float {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_float_is_finite() {
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(Float::new(bad), None);
        }
        assert_eq!(Float::new(1.5).map(Float::get), Some(1.5));
    }

    #[test]
    fn negative_zero_becomes_positive_zero() {
        let zero = Float::new(-0.0).unwrap();
        assert_eq!(zero.get().to_bits(), 0.0f64.to_bits());
    }

    #[test]
    fn floats_order_and_compare_by_value() {
        let float = |f| Float::new(f).unwrap();
        assert!(float(-1.5) < float(0.0));
        assert!(float(0.0) < float(1e300));
        assert_eq!(float(-0.0), float(0.0));
    }
}
