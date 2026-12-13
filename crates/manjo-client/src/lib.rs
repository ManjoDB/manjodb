//! The Rust remote client. It speaks the protocol and may depend only on spec/, never on engine crates. Placeholder.

/// Name of this crate.
pub const NAME: &str = "manjo-client";

#[cfg(test)]
mod tests {
    #[test]
    fn crate_has_its_name() {
        assert_eq!(super::NAME, env!("CARGO_PKG_NAME"));
    }
}
