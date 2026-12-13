//! IDs, values, and encodings shared by all crates.

mod compare;
mod encoding;
mod id;
mod value;

pub use compare::{Comparator, Operand, Truth, compare};
pub use encoding::{Corrupt, decode_value, encode_ordered, encode_value};
pub use id::{EdgeId, InvalidId, NodeId};
pub use value::{Float, Value};

/// Name of this crate.
pub const NAME: &str = "manjo-core";

#[cfg(test)]
mod tests {
    #[test]
    fn crate_has_its_name() {
        assert_eq!(super::NAME, env!("CARGO_PKG_NAME"));
    }
}
