//! The engine: a database that a Rust program opens (plan §14.6).
//!
//! ```no_run
//! use manjo_engine::{Database, Value};
//!
//! # fn main() -> Result<(), manjo_engine::Error> {
//! let db = Database::open("services.manjo")?;
//! db.push(r#"{"format": 1, "nodeTypes": {"Service": {"properties": {
//!     "name": {"kind": "string", "unique": true}}}}}"#, false)?;
//! let name = Some(Value::String("billing".into()));
//! let receipt = db.write(
//!     "write\n  add s: Service\n  set s.name = $name\n  show s._id\nend",
//!     &[("name".into(), name)].into(),
//! )?;
//! println!("{}", receipt.to_json());
//! let page = db.query("find s: Service\nshow s.name", &[].into())?;
//! println!("{}", page.to_json());
//! # Ok(())
//! # }
//! ```
//!
//! Reads see the latest commit when they begin, and nothing after it. Writes take
//! turns, in the order in which they ask.

mod backup;
mod bounds;
mod database;
mod error;
mod explain;
mod export;
mod find;
mod flight;
mod manifest;
mod page;
mod path_request;
mod paths;
mod plan;
mod queue;
mod read;
mod receipt;
mod snapshot;
mod sync;
mod transaction;
mod value;
mod write;

pub use bounds::{Bounds, Memory, Stop, Within};
pub use database::{Clock, Database, Options, Parameters};
pub use error::{Code, Error, Outcome, Result};
pub use explain::{Counted, Explanation, Operator, Profile, Profiled};
pub use manifest::{CopyKind, FileInfo, Manifest};
pub use manjo_core::{Catalog, EdgeId, Float, NodeId, Value};
pub use manjo_graph::Element;
pub use manjo_graph::check::{Depth, Kind, Problem, Report};
pub use manjo_graph::layout::Direction;
pub use page::{Column, Continuation, Page, StoppedBy};
pub use receipt::{Counts, Created, Receipt, Row};
pub use snapshot::{Edge, Node, Snapshot};
pub use transaction::Transaction;
pub use write::Lookup;
