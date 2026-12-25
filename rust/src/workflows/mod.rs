pub mod audit_unit;
pub mod discovery;
pub mod findings;
pub mod knowledge;
pub mod protocol_preparation;
pub mod repositories;

/// Verify before a Codex phase starts that every mapped MCP server is still
/// present, enabled and exposes its required tools. This catches configuration
/// drift after `register` (server renamed/removed/disabled) that would otherwise
/// let Codex start a session with silently missing tools.
pub async fn ensure_required_mcp_servers_ready(
    servers: &crate::mcp_config::McpServers,
) -> laravel::Result<()> {
    let codex = std::env::var("AUDITOR_CODEX_BIN")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "codex".to_owned());
    let codex_home = std::env::var("CODEX_HOME")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var("HOME")
                .ok()
                .filter(|value| !value.is_empty())
                .map(|home| std::path::PathBuf::from(home).join(".codex"))
        })
        .ok_or_else(|| {
            laravel::Error::msg(
                "HOME or CODEX_HOME must be configured to preflight the required MCP servers",
            )
        })?;
    crate::console::mcp_probe::verify_required_servers(
        std::path::Path::new(&codex),
        &codex_home,
        servers,
    )
    .await
}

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

/// Reject a Codex run whose stderr shows that one of the workflow's resolved
/// required MCP servers was omitted for the turn or failed to initialize.
pub fn ensure_required_mcp_servers_available(
    stderr: &str,
    servers: &crate::mcp_config::McpServers,
) -> laravel::Result<()> {
    let required = servers.names();
    for line in stderr.lines() {
        if line.contains("required MCP servers failed to initialize") {
            return Err(laravel::Error::msg(format!(
                "Codex could not start because a required MCP server failed to initialize: {}. Fix that MCP server and rerun bbWorkflow register.",
                line.trim()
            )));
        }
        if !line.contains("MCP server unavailable") {
            continue;
        }
        let Some(start) = line.find("server_name=\"") else {
            continue;
        };
        let rest = &line[start + "server_name=\"".len()..];
        let Some(end) = rest.find('"') else {
            continue;
        };
        let name = &rest[..end];
        if required.iter().any(|required| *required == name) {
            return Err(laravel::Error::msg(format!(
                "Codex omitted required MCP server {name} for this run: {}. The pipeline cannot continue without it; rerun bbWorkflow register and fix that MCP server.",
                line.trim()
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{ensure_no_approval_blocked_tools, ensure_required_mcp_servers_available};
    use crate::mcp_config::McpServers;

    fn custom_servers() -> McpServers {
        McpServers {
            web: "rooth".to_owned(),
            immunefi: "custom-immunefi".to_owned(),
            knowledge: "another-knowledge".to_owned(),
        }
    }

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

    #[test]
    fn rejects_an_omitted_required_mcp_server_using_the_resolved_name() {
        let stderr = "2026-12-22T00:00:00Z  WARN codex_mcp_startup: MCP server unavailable server_name=\"rooth\" reason=\"startup still pending; omitted from this turn\"\n";
        let error = ensure_required_mcp_servers_available(stderr, &custom_servers())
            .expect_err("omitted required server should fail");
        let message = error.to_string();
        assert!(message.contains("rooth"));
        assert!(message.contains("omitted"));
    }

    #[test]
    fn rejects_a_failed_required_mcp_startup() {
        let stderr = "2026-12-22T00:00:00Z ERROR codex_core::session: Failed to create session: required MCP servers failed to initialize: custom-immunefi: handshake failed\n";
        let error = ensure_required_mcp_servers_available(stderr, &custom_servers())
            .expect_err("required startup failure should fail");
        assert!(error.to_string().contains("failed to initialize"));
    }

    #[test]
    fn ignores_an_unrelated_optional_mcp_server_warning() {
        let stderr = "WARN codex_mcp_startup: MCP server unavailable server_name=\"github\" reason=\"startup still pending; omitted from this turn\"\n";
        ensure_required_mcp_servers_available(stderr, &custom_servers())
            .expect("optional server warning should not fail the phase");
    }
}
