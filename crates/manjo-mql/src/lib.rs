//! MQL front end: lexer, parser, and binder. The same front end serves the
//! oracle and the engine.
//!
//! The grammar is `spec/mql/mql.ebnf`; RFC-0002 closes what it leaves open.

pub mod ast;
mod bind;
mod diagnostic;
mod fingerprint;
pub mod ir;
mod lexer;
mod params;
mod parser;

pub use bind::{bind, compile, conditions};
pub use diagnostic::{Code, Diagnostic, Span, position};
pub use fingerprint::{fingerprint, request_fingerprint, sync_fingerprint};
pub use params::exact_float;
pub use parser::parse;
