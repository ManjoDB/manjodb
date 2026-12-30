//! The graph layer over a key-value store: records, adjacency, type membership,
//! unique indexes, receipts, the commit log, and checking.
//!
//! The schema is stored with the data, and changes like the data: in a commit,
//! with an entry in the log. Required properties and kinds are not enforced yet
//! (M4 task T4), and nothing makes data fit a new schema (T5 and T6).

pub mod check;
mod ends;
mod graph;
pub mod layout;
mod schema;
pub mod store;
pub mod sum;

pub use graph::{Element, Error, Graph, Identity, Request, Result, Snapshot, Transaction};
