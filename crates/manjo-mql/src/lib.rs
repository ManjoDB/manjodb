//! MQL front end: lexer and parser. The binder and IR follow in M1.4.
//!
//! The grammar is `spec/mql/mql.ebnf`; RFC-0002 closes what it leaves open.

pub mod ast;
mod diagnostic;
mod lexer;
mod parser;

pub use diagnostic::{Code, Diagnostic, Span, position};
pub use parser::parse;
