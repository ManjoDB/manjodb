//! HTTP protocol v1, authentication, and limits. Placeholder.

// Declared now so the crate graph is real; delete once code uses it.
use manjo_engine as _;

/// Name of this crate.
pub const NAME: &str = "manjo-server";

#[cfg(test)]
mod tests {
    #[test]
    fn crate_has_its_name() {
        assert_eq!(super::NAME, env!("CARGO_PKG_NAME"));
    }
}
