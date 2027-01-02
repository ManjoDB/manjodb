//! Node and edge IDs (RFC-0001 §3.1).

use std::fmt;
use std::str::FromStr;

/// The largest counter. The partition bits above it are zero until sharding exists.
const LAST: u64 = (1 << 52) - 1;

/// Text that is not a valid ID.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvalidId;

impl fmt::Display for InvalidId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("not a valid ID")
    }
}

impl std::error::Error for InvalidId {}

macro_rules! id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(u64);

        impl $name {
            /// The largest there can be.
            pub const LAST: Self = Self(LAST);

            /// `None` for 0, and for any value with a partition bit set.
            pub fn new(raw: u64) -> Option<Self> {
                (1..=LAST).contains(&raw).then_some(Self(raw))
            }

            /// The number behind the ID.
            pub fn get(self) -> u64 {
                self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.fmt(f)
            }
        }

        impl FromStr for $name {
            type Err = InvalidId;

            /// Reads `[1-9][0-9]*`, with no sign, space, or leading zero.
            fn from_str(text: &str) -> Result<Self, InvalidId> {
                if text.starts_with('0') || !text.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(InvalidId);
                }
                text.parse().ok().and_then(Self::new).ok_or(InvalidId)
            }
        }
    };
}

id!(
    /// Identifies a node.
    NodeId
);
id!(
    /// Identifies an edge. Edges are counted separately from nodes.
    EdgeId
);

#[cfg(test)]
mod tests {
    use super::*;

    const LAST: u64 = (1 << 52) - 1;

    #[test]
    fn an_id_is_a_counter_in_partition_zero() {
        assert_eq!(NodeId::new(1).map(NodeId::get), Some(1));
        assert_eq!(EdgeId::new(LAST).map(EdgeId::get), Some(LAST));
        assert_eq!(NodeId::new(0), None);
        assert_eq!(NodeId::new(LAST + 1), None);
        assert_eq!(EdgeId::new(u64::MAX), None);
    }

    #[test]
    fn id_text_is_a_plain_decimal_number() {
        assert_eq!("42".parse(), Ok(NodeId::new(42).unwrap()));
        assert_eq!(EdgeId::new(7).unwrap().to_string(), "7");
        for text in ["", "0", "01", "+1", "-1", " 1", "1.0", "4503599627370496"] {
            assert_eq!(text.parse::<NodeId>(), Err(InvalidId), "{text:?}");
        }
    }
}
