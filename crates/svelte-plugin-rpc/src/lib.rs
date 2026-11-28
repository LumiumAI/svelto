//! Persistent stdio JSON-RPC 2.0 plugin bridge.
//!
//! A plugin is a child process that reads one JSON-RPC request per line and
//! writes one response per line. [`ExternalPlugin`] implements both
//! [`svelte_ast::LanguageFrontend`] and [`svelte_ast::CodeGenerator`] using a
//! single process. The
//! [`RpcLanguageFrontend`] and [`RpcCodeGenerator`] adapters can also be used
//! independently or share a [`PluginClient`].
//!
//! Supported methods are `initialize`, `scan_balanced_expr`,
//! `parse_each_header`, `analyze`, and `generate`. Serializable Svelte AST
//! values are sent directly as JSON. In particular, `ScriptInfo::host_data`
//! travels as a JSON byte array and is restored without Unicode conversion.
//!
//! Child stderr is drained on a dedicated thread. Dropping the last clone
//! closes stdin, waits briefly for a graceful exit, and then kills the child if
//! necessary.

mod client;
mod config;
mod error;
mod frontend;
mod generator;
mod plugin;
mod protocol;

pub use client::PluginClient;
pub use config::PluginConfig;
pub use error::{PluginError, RpcError};
pub use frontend::RpcLanguageFrontend;
pub use generator::RpcCodeGenerator;
pub use plugin::{ExternalPlugin, RpcPlugin};
pub use protocol::{EachHeaderResult, InitializeResult, ScanResult};
