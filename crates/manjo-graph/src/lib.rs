//! The graph layer over a key-value store: records, adjacency, indexes, catalog,
//! constraints, and checking. So far, only the store under it.

// Declared now so the crate graph is real; delete once code uses it.
use manjo_core as _;

pub mod store;
