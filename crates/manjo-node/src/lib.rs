//! Node-API glue for an embedded Node.js binding, packaged by packages/embedded. Placeholder.

// Declared now so the crate graph is real; delete once code uses it.
use manjo_engine as _;

/// Name of this crate.
pub const NAME: &str = "manjo-node";

#[cfg(test)]
mod tests {
    #[test]
    fn crate_has_its_name() {
        assert_eq!(super::NAME, env!("CARGO_PKG_NAME"));
    }
}
