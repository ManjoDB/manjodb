//! IDs, values, and encodings shared by all crates.

mod catalog;
mod compare;
mod encoding;
mod id;
mod json;
mod migration;
mod value;
mod wire;

pub use catalog::{
    Catalog, CatalogId, Kind, NodeType, Part, Parts, Property, RelationshipType, SchemaError,
    rename_hints,
};
pub use compare::{Comparator, Operand, Truth, compare};
pub use encoding::{Corrupt, decode_value, encode_ordered, encode_value};
pub use id::{EdgeId, InvalidId, NodeId};
pub use json::parse_strict;
pub use migration::{
    CatalogCode, CatalogError, Change, Migration, Step, Target, migration_checksum, migration_file,
};
pub use value::{Float, Value};
pub use wire::{InvalidValue, value_from_json, value_to_json};

/// Name of this crate.
pub const NAME: &str = "manjo-core";

#[cfg(test)]
mod tests {
    #[test]
    fn crate_has_its_name() {
        assert_eq!(super::NAME, env!("CARGO_PKG_NAME"));
    }
}
