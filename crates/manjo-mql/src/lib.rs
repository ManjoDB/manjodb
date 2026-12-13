//! MQL: lexer, parser, binder, and diagnostics. Placeholder until milestone M1.

// Declared now so the crate graph is real; delete once code uses it.
use manjo_core as _;

/// Name of this crate.
pub const NAME: &str = "manjo-mql";

#[cfg(test)]
mod tests {
    #[test]
    fn crate_has_its_name() {
        assert_eq!(super::NAME, env!("CARGO_PKG_NAME"));
    }
}
