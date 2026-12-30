//! The graph layer over a key-value store: records, adjacency, type membership,
//! unique indexes, receipts, the commit log, and checking.
//!
//! The schema is stored with the data, and changes like the data: in a commit,
//! with an entry in the log. Every write must leave data that fits the schema.
//! Nothing makes data fit a new schema yet (M4 tasks T5 and T6).

pub mod check;
mod ends;
mod graph;
pub mod layout;
mod schema;
pub mod store;
pub mod sum;

pub use graph::{Element, Error, Graph, Identity, Request, Result, Snapshot, Transaction};
