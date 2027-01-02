//! Protocol v1 over HTTP, for programs on this computer (RFC-0012).
//!
//! It listens on this computer only, and there is no way to change that. Every request
//! but the one for its health needs a token, and web pages are refused.

mod answer;
mod logins;
mod server;

pub use logins::{ADMIN_TOKEN, Login, LoginError, Role, create, create_admin, list, revoke};
pub use server::{Limits, Log, PORT, ServeError, Server, asked_to_stop};
