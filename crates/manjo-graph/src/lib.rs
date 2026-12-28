//! The graph layer over a key-value store: records, adjacency, type membership,
//! unique indexes, receipts, the commit log, and checking.
//!
//! This is the prototype of M3 (task T5). It keeps what storage experiments
//! need. The schema is given when the database is opened and is not stored, and
//! required properties and kinds are not enforced; both come with M4.

pub mod check;
mod ends;
mod graph;
pub mod layout;
pub mod store;
pub mod sum;

pub use graph::{Element, Error, Graph, Request, Result, Snapshot, Transaction};
