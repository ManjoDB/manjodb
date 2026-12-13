//! The graph layer over a key-value store: records, adjacency, indexes, catalog, constraints, and checking. Placeholder.

// Declared now so the crate graph is real; delete once code uses it.
use manjo_core as _;

/// Name of this crate.
pub const NAME: &str = "manjo-graph";

#[cfg(test)]
mod tests {
    #[test]
    fn crate_has_its_name() {
        assert_eq!(super::NAME, env!("CARGO_PKG_NAME"));
    }
}
