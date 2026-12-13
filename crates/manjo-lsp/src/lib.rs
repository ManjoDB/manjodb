//! Language server for MQL, behind `manjo lsp`. Placeholder.

// Declared now so the crate graph is real; delete once code uses them.
use manjo_core as _;
use manjo_mql as _;

/// Name of this crate.
pub const NAME: &str = "manjo-lsp";

#[cfg(test)]
mod tests {
    #[test]
    fn crate_has_its_name() {
        assert_eq!(super::NAME, env!("CARGO_PKG_NAME"));
    }
}
