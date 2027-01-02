//! The reference evaluator: a database in memory, and the oracle that the engine
//! is tested against. It favors being obviously right over being fast, and it
//! does no I/O and uses no threads.

mod database;
mod find;
mod load;
mod migrate;
mod page;
mod paths;
mod read;
mod receipt;
mod requests;
mod sync;
mod write;

pub use database::Database;
pub use load::LoadError;
pub use page::{Column, Continuation, Limits, Page};
pub use paths::PathError;
pub use receipt::{Counts, Created, Receipt};
pub use requests::Lookup;
