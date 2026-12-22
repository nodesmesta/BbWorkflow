pub const ENV_WEB_SERVER: &str = "AUDITOR_MCP_WEB_SERVER";
pub const ENV_IMMUNEFI_SERVER: &str = "AUDITOR_MCP_IMMUNEFI_SERVER";
pub const ENV_KNOWLEDGE_SERVER: &str = "AUDITOR_MCP_KNOWLEDGE_SERVER";
pub const ENV_KNOWLEDGE_MANAGED: &str = "AUDITOR_MCP_KNOWLEDGE_MANAGED";

/// True when the resolved Knowledge capability is served by the bundled local
/// Knowledge index, false when an existing external MCP server provides it.
pub fn knowledge_provider_is_managed() -> laravel::Result<bool> {
    let value = std::env::var(ENV_KNOWLEDGE_MANAGED)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            laravel::Error::msg(format!(
                "{ENV_KNOWLEDGE_MANAGED} is missing from the runtime configuration; run `bbWorkflow register` to record the resolved MCP server mapping"
            ))
        })?;
    match value.as_str() {
        "true" => Ok(true),
        "false" => Ok(false),
        other => Err(laravel::Error::msg(format!(
            "{ENV_KNOWLEDGE_MANAGED} contains an invalid boolean value: {other:?}"
        ))),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpServers {
    pub web: String,
    pub immunefi: String,
    pub knowledge: String,
}

impl McpServers {
    pub fn from_env() -> laravel::Result<Self> {
        Ok(Self {
            web: read_server_name(ENV_WEB_SERVER)?,
            immunefi: read_server_name(ENV_IMMUNEFI_SERVER)?,
            knowledge: read_server_name(ENV_KNOWLEDGE_SERVER)?,
        })
    }

    pub fn names(&self) -> [&str; 3] {
        [&self.web, &self.immunefi, &self.knowledge]
    }

    pub fn env_pairs(&self) -> [(&'static str, &str); 3] {
        [
            (ENV_WEB_SERVER, &self.web),
            (ENV_IMMUNEFI_SERVER, &self.immunefi),
            (ENV_KNOWLEDGE_SERVER, &self.knowledge),
        ]
    }
}

fn read_server_name(key: &str) -> laravel::Result<String> {
    let value = std::env::var(key)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            laravel::Error::msg(format!(
                "{key} is missing from the runtime configuration; run `bbWorkflow register` to resolve the required MCP servers before starting the workflow"
            ))
        })?;
    if !is_valid_server_name(&value) {
        return Err(laravel::Error::msg(format!(
            "{key} contains an invalid MCP server name: {value:?}"
        )));
    }
    Ok(value)
}

pub fn is_mcp_server_header(line: &str, name: &str) -> bool {
    let trimmed = line.trim();
    let Some(inner) = trimmed
        .strip_prefix("[mcp_servers.")
        .and_then(|value| value.strip_suffix(']'))
    else {
        return false;
    };
    if inner == format!("\"{name}\"") || inner == format!("'{name}'") {
        return true;
    }
    !name.contains('.') && inner == name
}

pub fn is_valid_server_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '_' | '-' | '.'))
        && value.chars().next().is_some_and(|character| character.is_ascii_alphanumeric())
}

#[cfg(test)]
mod tests {
    use super::{is_mcp_server_header, is_valid_server_name};

    #[test]
    fn accepts_custom_server_names() {
        assert!(is_valid_server_name("rooth"));
        assert!(is_valid_server_name("my_bright.data-1"));
    }

    #[test]
    fn matches_unquoted_and_quoted_toml_server_headers() {
        assert!(is_mcp_server_header(" [mcp_servers.rooth] ", "rooth"));
        assert!(is_mcp_server_header("[mcp_servers.\"a.b\"]", "a.b"));
        assert!(is_mcp_server_header("[mcp_servers.'a.b']", "a.b"));
        assert!(!is_mcp_server_header("[mcp_servers.rooth.env]", "rooth"));
        assert!(!is_mcp_server_header("[mcp_servers.\"a.b.env\"]", "a.b"));
        assert!(!is_mcp_server_header("[mcp_servers.a.b]", "a.b"));
    }

    #[test]
    fn rejects_names_that_would_break_config_sections() {
        assert!(!is_valid_server_name(""));
        assert!(!is_valid_server_name("bad name"));
        assert!(!is_valid_server_name("bad]name"));
        assert!(!is_valid_server_name("-leading"));
    }
}
