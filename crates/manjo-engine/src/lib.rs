//! The engine: a database that a Rust program opens (plan §14.6).
//!
//! ```no_run
//! use manjo_engine::{Database, Value};
//!
//! # fn main() -> Result<(), manjo_engine::Error> {
//! let db = Database::open("services.manjo")?;
//! db.push(r#"{"format": 1, "nodeTypes": {"Service": {"properties": {
//!     "name": {"kind": "string", "unique": true}}}}}"#, false)?;
//! db.write_tx(|tx| {
//!     tx.add_node("Service", [("name", Value::String("billing".into()))])
//! })?;
//! # Ok(())
//! # }
//! ```
//!
//! Reads see the latest commit when they begin, and nothing after it. Writes take
//! turns, in the order in which they ask.

mod database;
mod error;
mod queue;
mod snapshot;
mod transaction;

pub use database::{Clock, Database, Options};
pub use error::{Code, Error, Outcome, Result};
pub use manjo_core::{Catalog, EdgeId, Float, NodeId, Value};
pub use manjo_graph::layout::Direction;
pub use snapshot::{Edge, Node, Snapshot};
pub use transaction::Transaction;
