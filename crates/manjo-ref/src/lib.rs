//! The reference evaluator: a database in memory, and the oracle that the engine
//! is tested against. It favors being obviously right over being fast, and it
//! does no I/O and uses no threads.

mod database;
mod load;
mod page;
mod read;

pub use database::Database;
pub use load::LoadError;
pub use page::{Column, Continuation, Limits, Page};
