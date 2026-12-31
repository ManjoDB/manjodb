//! The graph layer over a key-value store: records, adjacency, type membership,
//! unique indexes, receipts, the commit log, and checking.
//!
//! The schema is stored with the data, and changes like the data: in a commit,
//! with an entry in the log. Every write, a migration too, must leave data that
//! fits the schema.

pub mod check;
pub mod copy;
mod ends;
mod graph;
pub mod import;
pub mod layout;
mod rebuild;
mod schema;
pub mod store;
pub mod sum;

pub use graph::{
    Effect, Element, Error, FORMAT, Graph, INDEXED_BYTES, Identity, Limits, Request, Result,
    Snapshot, Transaction, Windows, made, unrecorded_id,
};
pub use rebuild::rebuild;
