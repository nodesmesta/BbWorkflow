pub mod audit_unit;
pub mod discovery;
pub mod knowledge;
pub mod protocol_preparation;
pub mod repositories;

/// Reject a Codex run whose own event log shows an MCP tool call blocked by the
/// approval policy, instead of letting it fail later with a generic message.
pub fn ensure_no_approval_blocked_tools(events: &str) -> laravel::Result<()> {
    for line in events.lines() {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        let item = value.get("item").unwrap_or(&value);
        if item.get("type").and_then(|value| value.as_str()) != Some("mcp_tool_call") {
            continue;
        }
        let Some(message) = item
            .pointer("/error/message")
            .and_then(|value| value.as_str())
        else {
            continue;
        };
        if !message.to_lowercase().contains("requires approval") {
            continue;
        }
        let server = item
            .get("server")
            .and_then(|value| value.as_str())
            .unwrap_or("unknown");
        let tool = item
            .get("tool")
            .and_then(|value| value.as_str())
            .unwrap_or("unknown");
        return Err(laravel::Error::msg(format!(
            "Codex blocked MCP tool call {server}.{tool}: {message}. Set default_tools_approval_mode = \"approve\" on that Codex MCP server and rerun bbWorkflow register."
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::ensure_no_approval_blocked_tools;

    #[test]
    fn rejects_an_approval_blocked_mcp_tool_call() {
        let events = "{\"type\":\"item.completed\",\"item\":{\"id\":\"item_9\",\"type\":\"mcp_tool_call\",\"server\":\"immunefi\",\"tool\":\"get_program_assets\",\"arguments\":{},\"result\":null,\"error\":{\"message\":\"MCP tool call requires approval, but approval policy is never\"},\"status\":\"failed\"}}\n";
        let error = ensure_no_approval_blocked_tools(events).expect_err("approval block should fail");
        let message = error.to_string();
        assert!(message.contains("immunefi.get_program_assets"));
        assert!(message.contains("default_tools_approval_mode"));
    }

    #[test]
    fn accepts_a_clean_event_log() {
        let events = "{\"type\":\"item.completed\",\"item\":{\"id\":\"item_1\",\"type\":\"mcp_tool_call\",\"server\":\"immunefi\",\"tool\":\"get_all_project_ids\",\"arguments\":{},\"result\":null,\"error\":null,\"status\":\"completed\"}}\n{\"type\":\"turn.completed\"}\nnot json\n";
        ensure_no_approval_blocked_tools(events).expect("clean events should pass");
    }
}
