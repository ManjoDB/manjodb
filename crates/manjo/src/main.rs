//! The `manjo` binary.

// Declared now so the crate graph is real; delete once code uses them.
use manjo_mql as _;
use manjo_ref as _;

fn version_line() -> String {
    format!("manjo {}", env!("CARGO_PKG_VERSION"))
}

fn main() {
    println!("{}", version_line());
}

#[cfg(test)]
mod tests {
    #[test]
    fn version_line_names_the_binary() {
        assert!(super::version_line().starts_with("manjo "));
    }
}
