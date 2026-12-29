//! Language server support: starting installed servers, talking LSP to them over stdio,
//! and keeping open files in sync. No UI.
pub mod catalog;
mod client;
pub mod install;
pub mod servers;
mod symbols;
pub mod transport;
mod twins;
pub mod uri;

pub use client::{Error, Server, ServerEvent};
pub use lsp_types;
pub use servers::ServerSpec;
pub use symbols::Symbol;
