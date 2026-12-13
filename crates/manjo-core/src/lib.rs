//! IDs, values, and encodings shared by all crates.

/// Name of this crate.
pub const NAME: &str = "manjo-core";

#[cfg(test)]
mod tests {
    #[test]
    fn crate_has_its_name() {
        assert_eq!(super::NAME, env!("CARGO_PKG_NAME"));
    }
}
