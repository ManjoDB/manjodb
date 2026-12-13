//! In-memory reference evaluator, the test oracle. Placeholder until milestone M1.

// Declared now so the crate graph is real; delete once code uses them.
use manjo_core as _;
use manjo_mql as _;

/// Name of this crate.
pub const NAME: &str = "manjo-ref";

#[cfg(test)]
mod tests {
    #[test]
    fn crate_has_its_name() {
        assert_eq!(super::NAME, env!("CARGO_PKG_NAME"));
    }
}
