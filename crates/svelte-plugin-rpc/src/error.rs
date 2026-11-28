use std::fmt;
use std::io;

use serde::Deserialize;
use serde_json::Value;

use svelte_ast::{CompileError, Diagnostic, ParseError};

/// Failure while starting, communicating with, or shutting down a plugin.
#[derive(Debug)]
pub enum PluginError {
    /// An operating-system error occurred.
    Io(io::Error),
    /// A JSON value could not be encoded or decoded.
    Json(serde_json::Error),
    /// The plugin violated the JSON-RPC or Svelte plugin protocol.
    Protocol(String),
    /// The plugin returned a JSON-RPC error response.
    Rpc(RpcError),
    /// An internal mutex was poisoned by an earlier panic.
    MutexPoisoned,
    /// The connection has already been shut down.
    Closed,
}

impl PluginError {
    pub(crate) fn protocol(message: impl Into<String>) -> Self {
        Self::Protocol(message.into())
    }
}

/// The standard `error` member of a JSON-RPC 2.0 response.
#[derive(Clone, Debug, Deserialize)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
    #[serde(default)]
    pub data: Option<Value>,
}

impl RpcError {
    fn diagnostics(self) -> Vec<Diagnostic> {
        let fallback_code = format!("RPC_{}", self.code);
        if let Some(data) = &self.data {
            if let Some(value) = data.get("diagnostics") {
                if let Ok(mut diagnostics) =
                    serde_json::from_value::<Vec<Diagnostic>>(value.clone())
                {
                    if !diagnostics.is_empty() {
                        for diagnostic in &mut diagnostics {
                            if diagnostic.code.is_none() {
                                diagnostic.code = Some(fallback_code.clone());
                            }
                        }
                        return diagnostics;
                    }
                }
            }
        }

        let mut message = self.message;
        if let Some(data) = self.data {
            if !data.is_null() {
                message.push_str(": ");
                message.push_str(&data.to_string());
            }
        }
        vec![Diagnostic::error(message).with_code(fallback_code)]
    }
}

impl fmt::Display for PluginError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "plugin I/O error: {error}"),
            Self::Json(error) => write!(f, "plugin JSON error: {error}"),
            Self::Protocol(message) => write!(f, "plugin protocol error: {message}"),
            Self::Rpc(error) => write!(f, "plugin RPC error {}: {}", error.code, error.message),
            Self::MutexPoisoned => f.write_str("plugin connection mutex was poisoned"),
            Self::Closed => f.write_str("plugin connection is closed"),
        }
    }
}

impl std::error::Error for PluginError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Json(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for PluginError {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}

impl From<serde_json::Error> for PluginError {
    fn from(value: serde_json::Error) -> Self {
        Self::Json(value)
    }
}

impl From<PluginError> for ParseError {
    fn from(value: PluginError) -> Self {
        match value {
            PluginError::Rpc(error) => ParseError {
                diagnostics: error.diagnostics(),
            },
            other => ParseError::new(other.to_string()),
        }
    }
}

impl From<PluginError> for CompileError {
    fn from(value: PluginError) -> Self {
        match value {
            PluginError::Rpc(error) => CompileError {
                diagnostics: error.diagnostics(),
            },
            other => CompileError::new(other.to_string()),
        }
    }
}
