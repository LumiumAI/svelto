use serde::{Deserialize, Serialize};
use serde_json::Value;
use svelte_ast::{EachHeader, Expression, LexerSpec};

use crate::{PluginError, RpcError};

/// Metadata returned by the plugin's `initialize` request.
#[derive(Clone, Debug, Default, Eq, PartialEq, Deserialize, Serialize)]
pub struct InitializeResult {
    #[serde(default)]
    pub lang_id: Option<String>,
    #[serde(default)]
    pub target_id: Option<String>,
    #[serde(default)]
    pub supported_frontends: Option<Vec<String>>,
    #[serde(default)]
    pub lexer_spec: Option<LexerSpec>,
}

/// Result of `scan_balanced_expr`.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct ScanResult {
    pub end: usize,
}

/// Result of `parse_each_header`.
///
/// `new_exprs` contains complete expressions whose ids begin at the
/// `next_expr_id` supplied in the request.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct EachHeaderResult {
    pub header: EachHeader,
    pub new_exprs: Vec<Expression>,
}

#[derive(Serialize)]
pub(super) struct Request<'a> {
    pub jsonrpc: &'a str,
    pub id: u64,
    pub method: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
}

pub(super) fn decode_response(line: &str, expected_id: u64) -> Result<Value, PluginError> {
    let value: Value = serde_json::from_str(line)
        .map_err(|error| PluginError::protocol(format!("invalid response JSON: {error}")))?;
    let object = value
        .as_object()
        .ok_or_else(|| PluginError::protocol("response is not a JSON object"))?;

    if object.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Err(PluginError::protocol(
            "response jsonrpc member must be \"2.0\"",
        ));
    }

    let id = object
        .get("id")
        .ok_or_else(|| PluginError::protocol("response is missing its id"))?;
    let has_error = object.contains_key("error");
    let id_matches = id.as_u64() == Some(expected_id) || (has_error && id.is_null());
    if !id_matches {
        return Err(PluginError::protocol(format!(
            "response id {id} does not match request id {expected_id}"
        )));
    }

    match (object.get("result"), object.get("error")) {
        (Some(_), Some(_)) => Err(PluginError::protocol(
            "response cannot contain both result and error",
        )),
        (None, None) => Err(PluginError::protocol(
            "response contains neither result nor error",
        )),
        (Some(result), None) => Ok(result.clone()),
        (None, Some(error)) => {
            let error = serde_json::from_value::<RpcError>(error.clone())
                .map_err(|error| PluginError::protocol(format!("invalid RPC error: {error}")))?;
            Err(PluginError::Rpc(error))
        }
    }
}
