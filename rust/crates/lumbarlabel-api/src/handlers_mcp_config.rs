//! MCP client configuration endpoint payload builder.
//!
//! Mirrors `src/lumbarlabel/api/handlers_mcp_config.py`.

use lumbarlabel_core::mcp_config::build_mcp_config_default;
use serde_json::Value;

use crate::common::{query_value, ApiError, ApiResult, Query};
use crate::state::ApiState;

pub fn mcp_config_payload(state: &ApiState, query: &Query) -> ApiResult<Value> {
    let client = query_value(query, "client", false, Some("claude"))?
        .unwrap_or_else(|| "claude".to_string());
    let data_root = state.data_root();
    build_mcp_config_default(&data_root, &client)
        .map_err(|err| ApiError::bad_request("invalid client", err))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcp_config_payload_defaults_and_rejects_unknown_client() {
        let temp = tempfile::tempdir().unwrap();
        let data_root = temp.path().join("data");
        let state = ApiState::new(Some(data_root.to_str().unwrap()), None);

        let default = mcp_config_payload(&state, &Query::new()).unwrap();
        assert_eq!(default["client"], "claude");
        assert_eq!(default["client_label"], "Claude Desktop");
        assert_eq!(
            default["env"]["LUMBARLABEL_DATA_ROOT"],
            state.data_root().to_string_lossy().as_ref()
        );
        assert!(default["config"].get("mcpServers").is_some());

        let vscode: Query = [("client".to_string(), vec!["vscode".to_string()])]
            .into_iter()
            .collect();
        let vscode_payload = mcp_config_payload(&state, &vscode).unwrap();
        assert_eq!(vscode_payload["client"], "vscode");
        assert!(vscode_payload["config"].get("servers").is_some());

        let bad: Query = [("client".to_string(), vec!["bad".to_string()])]
            .into_iter()
            .collect();
        let err = mcp_config_payload(&state, &bad).unwrap_err();
        assert_eq!(err.status, 400);
        assert_eq!(err.message, "invalid client");
    }
}
