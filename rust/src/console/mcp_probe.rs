use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use http::{HeaderName, HeaderValue};
use rmcp::model::{ClientConfig, ProtocolVersion};
use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
use rmcp::transport::{StreamableHttpClientTransport, TokioChildProcess};
use rmcp::ServiceExt;
use serde::de::{Deserializer as _, MapAccess, Visitor};
use serde_json::Value;

use crate::mcp_config::{
    ENV_IMMUNEFI_SERVER, ENV_KNOWLEDGE_SERVER, ENV_WEB_SERVER, McpServers, is_valid_server_name,
};

struct Capability {
    label: &'static str,
    env_var: &'static str,
    required_tools: &'static [&'static str],
}

const CAPABILITIES: &[Capability] = &[
    Capability {
        label: "web/browser",
        env_var: ENV_WEB_SERVER,
        required_tools: &[
            "scraping_browser_navigate",
            "scraping_browser_get_text",
            "scraping_browser_network_requests",
            "web_fetch",
        ],
    },
    Capability {
        label: "Immunefi",
        env_var: ENV_IMMUNEFI_SERVER,
        required_tools: &[
            "get_all_project_ids",
            "search_program",
            "get_program_assets",
            "get_impacts",
        ],
    },
    Capability {
        label: "Knowledge",
        env_var: ENV_KNOWLEDGE_SERVER,
        required_tools: &["search_knowledge"],
    },
];

struct ServerDescriptor {
    name: String,
    enabled: bool,
    startup_timeout_sec: f64,
    transport: Value,
}

#[derive(Debug)]
pub(crate) struct ProbedServers {
    results: BTreeMap<String, Result<Vec<String>, String>>,
    disabled: Vec<String>,
}

impl ProbedServers {
    fn capability(env_var: &str) -> &'static Capability {
        CAPABILITIES
            .iter()
            .find(|capability| capability.env_var == env_var)
            .expect("unknown MCP capability environment variable")
    }

    fn providers(&self, env_var: &str) -> Vec<String> {
        let capability = Self::capability(env_var);
        self.results
            .iter()
            .filter_map(|(name, outcome)| match outcome {
                Ok(tools)
                    if capability
                        .required_tools
                        .iter()
                        .all(|required| tools.iter().any(|tool| tool == required)) =>
                {
                    Some(name.clone())
                }
                _ => None,
            })
            .collect()
    }

    pub fn missing(&self, env_var: &str) -> bool {
        self.providers(env_var).is_empty()
    }

    pub fn provider(&self, env_var: &str) -> Option<String> {
        let matches = self.providers(env_var);
        (matches.len() == 1).then(|| matches[0].clone())
    }

    pub fn ensure_unambiguous(&self, env_var: &str) -> laravel::Result<()> {
        let capability = Self::capability(env_var);
        let matches = self.providers(env_var);
        if matches.len() > 1 {
            return Err(laravel::Error::msg(format!(
                "Multiple enabled Codex MCP servers ({}: {}) provide the required {} capability; the mapping is ambiguous. Keep one provider of tools [{}] and rerun `bbWorkflow register`.",
                matches.len(),
                matches.join(", "),
                capability.label,
                capability.required_tools.join(", ")
            )));
        }
        Ok(())
    }

    fn missing_error(&self, capability: &Capability) -> laravel::Error {
        let mut diagnostics = Vec::new();
        for (name, outcome) in &self.results {
            match outcome {
                Ok(tools) => {
                    let missing = capability
                        .required_tools
                        .iter()
                        .filter(|required| !tools.iter().any(|tool| tool == *required))
                        .copied()
                        .collect::<Vec<_>>();
                    diagnostics.push(format!("{name}: missing [{}]", missing.join(", ")));
                }
                Err(error) => diagnostics.push(format!("{name}: probe failed ({error})")),
            }
        }
        let disabled_note = if self.disabled.is_empty() {
            String::new()
        } else {
            format!(" Disabled servers skipped: {}.", self.disabled.join(", "))
        };
        laravel::Error::msg(format!(
            "No enabled Codex MCP server provides the required {} capability (tools: [{}]). Probed servers: {}.{} Configure that MCP server in Codex and rerun `bbWorkflow register`.",
            capability.label,
            capability.required_tools.join(", "),
            diagnostics.join("; "),
            disabled_note
        ))
    }

    pub fn resolve(self) -> laravel::Result<McpServers> {
        let mut web = None;
        let mut immunefi = None;
        let mut knowledge = None;
        for capability in CAPABILITIES {
            let matches = self.providers(capability.env_var);
            match matches.len() {
                1 => {
                    let provider = matches[0].clone();
                    match capability.env_var {
                        ENV_WEB_SERVER => web = Some(provider),
                        ENV_IMMUNEFI_SERVER => immunefi = Some(provider),
                        ENV_KNOWLEDGE_SERVER => knowledge = Some(provider),
                        _ => {}
                    }
                }
                0 => return Err(self.missing_error(capability)),
                _ => {
                    self.ensure_unambiguous(capability.env_var)?;
                }
            }
        }
        let missing_capability = |label: &str| {
            laravel::Error::msg(format!(
                "The {} capability did not resolve to a configured MCP server",
                label
            ))
        };
        Ok(McpServers {
            web: web.ok_or_else(|| missing_capability("web/browser"))?,
            immunefi: immunefi.ok_or_else(|| missing_capability("Immunefi"))?,
            knowledge: knowledge.ok_or_else(|| missing_capability("Knowledge"))?,
        })
    }

    fn verify_required(&self, servers: &McpServers) -> laravel::Result<()> {
        for (env_var, name) in [
            (ENV_WEB_SERVER, servers.web.as_str()),
            (ENV_IMMUNEFI_SERVER, servers.immunefi.as_str()),
            (ENV_KNOWLEDGE_SERVER, servers.knowledge.as_str()),
        ] {
            let capability = Self::capability(env_var);
            if self.disabled.iter().any(|disabled| disabled == name) {
                return Err(laravel::Error::msg(format!(
                    "Mapped {} MCP server {name} is disabled in Codex; enable it or rerun `bbWorkflow register` to resolve the configured servers again.",
                    capability.label
                )));
            }
            let Some(outcome) = self.results.get(name) else {
                return Err(laravel::Error::msg(format!(
                    "Mapped {} MCP server {name} is no longer configured in Codex; rerun `bbWorkflow register` to resolve the configured servers again.",
                    capability.label
                )));
            };
            match outcome {
                Ok(tools) => {
                    let missing = capability
                        .required_tools
                        .iter()
                        .filter(|required| !tools.iter().any(|tool| tool == *required))
                        .copied()
                        .collect::<Vec<_>>();
                    if !missing.is_empty() {
                        return Err(laravel::Error::msg(format!(
                            "Mapped {} MCP server {name} no longer provides the required tools [{}]; rerun `bbWorkflow register` to resolve the configured servers again.",
                            capability.label,
                            missing.join(", ")
                        )));
                    }
                }
                Err(error) => {
                    return Err(laravel::Error::msg(format!(
                        "Mapped {} MCP server {name} failed its preflight probe: {error}. Fix that MCP server or rerun `bbWorkflow register`.",
                        capability.label
                    )));
                }
            }
        }
        Ok(())
    }
}

pub(crate) async fn probe_configured_servers(
    codex: &Path,
    codex_home: &Path,
    environment: Option<&BTreeMap<String, String>>,
) -> laravel::Result<ProbedServers> {
    probe_configured_servers_matching(codex, codex_home, None, environment).await
}

pub async fn verify_required_servers(
    codex: &Path,
    codex_home: &Path,
    servers: &McpServers,
) -> laravel::Result<()> {
    verify_required_servers_with_environment(codex, codex_home, servers, None).await
}

pub async fn verify_required_servers_with_environment(
    codex: &Path,
    codex_home: &Path,
    servers: &McpServers,
    environment: Option<&BTreeMap<String, String>>,
) -> laravel::Result<()> {
    verify_required_config(codex_home, servers)?;
    let names = servers.names();
    let probed =
        probe_configured_servers_matching(codex, codex_home, Some(&names), environment).await?;
    probed.verify_required(servers)
}

fn verify_required_config(codex_home: &Path, servers: &McpServers) -> laravel::Result<()> {
    let config_path = codex_home.join("config.toml");
    let contents = std::fs::read_to_string(&config_path).map_err(|error| {
        laravel::Error::msg(format!(
            "Could not read Codex config at {}: {error}; rerun `bbWorkflow register`",
            config_path.display()
        ))
    })?;
    let problems = required_config_problems(&contents, servers);
    if !problems.is_empty() {
        return Err(laravel::Error::msg(format!(
            "Codex config drift detected: {}. Rerun `bbWorkflow register` to restore the required MCP settings.",
            problems.join("; ")
        )));
    }
    Ok(())
}

fn required_config_problems(contents: &str, servers: &McpServers) -> Vec<String> {
    let lines = contents.lines().collect::<Vec<_>>();
    let mut problems = Vec::new();
    for (label, name) in [
        ("web/browser", servers.web.as_str()),
        ("Immunefi", servers.immunefi.as_str()),
        ("Knowledge", servers.knowledge.as_str()),
    ] {
        let header = format!("[mcp_servers.{name}]");
        let Some(start) = lines
            .iter()
            .position(|line| crate::mcp_config::is_mcp_server_header(line, name))
        else {
            problems.push(format!(
                "mapped {label} MCP server {name} has no {header} table"
            ));
            continue;
        };
        let end = lines
            .iter()
            .enumerate()
            .skip(start + 1)
            .find(|(_, line)| line.trim_start().starts_with('['))
            .map(|(index, _)| index)
            .unwrap_or(lines.len());
        for (key, expected) in [
            ("required", "true"),
            ("default_tools_approval_mode", "approve"),
        ] {
            let found = lines[start + 1..end].iter().any(|line| {
                let trimmed = line.trim();
                trimmed.split_once('=').is_some_and(|(existing_key, value)| {
                    existing_key.trim() == key
                        && value
                            .trim()
                            .trim_matches(|character| character == '"' || character == '\'')
                            == expected
                })
            });
            if !found {
                problems.push(format!(
                    "mapped {label} MCP server {name} is missing {key} = {expected} in [{header}]"
                ));
            }
        }
    }
    problems
}

async fn probe_configured_servers_matching(
    codex: &Path,
    codex_home: &Path,
    only: Option<&[&str]>,
    environment: Option<&BTreeMap<String, String>>,
) -> laravel::Result<ProbedServers> {
    let shared_environment = environment.cloned().map(std::sync::Arc::new);
    let servers = list_servers(codex, codex_home)?;
    let disabled = servers
        .iter()
        .filter(|server| !server.enabled)
        .map(|server| server.name.clone())
        .collect::<Vec<_>>();
    let mut handles = Vec::new();
    for server in servers.iter().filter(|server| {
        server.enabled
            && only.is_none_or(|names| names.iter().any(|name| *name == server.name))
    }) {
        let name = server.name.clone();
        let transport = server.transport.clone();
        let timeout = Duration::from_secs_f64(server.startup_timeout_sec.clamp(5.0, 300.0));
        let filters = load_tool_filters(codex, codex_home, &name)?;
        let environment = shared_environment.clone();
        let codex_home = codex_home.to_path_buf();
        handles.push((
            name.clone(),
            filters,
            tokio::spawn(async move {
                probe_transport(transport, timeout, environment, codex_home, name).await
            }),
        ));
    }
    let mut results = BTreeMap::new();
    for (name, (enabled_tools, disabled_tools), handle) in handles {
        let mut outcome = match handle.await {
            Ok(outcome) => outcome,
            Err(error) => Err(format!("probe task failed: {error}")),
        };
        if let Ok(tools) = &mut outcome {
            apply_tool_filters(tools, enabled_tools.as_deref(), disabled_tools.as_deref());
        }
        results.insert(name, outcome);
    }
    Ok(ProbedServers { results, disabled })
}

fn load_tool_filters(
    codex: &Path,
    codex_home: &Path,
    name: &str,
) -> laravel::Result<(Option<Vec<String>>, Option<Vec<String>>)> {
    let output = Command::new(codex)
        .args(["mcp", "get", name, "--json"])
        .env("CODEX_HOME", codex_home)
        .output()
        .map_err(|error| {
            laravel::Error::msg(format!(
                "Could not inspect Codex MCP server {name}: {error}"
            ))
        })?;
    if !output.status.success() {
        return Err(laravel::Error::msg(format!(
            "Codex MCP server inspection failed for {name}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    let value: Value = serde_json::from_slice(&output.stdout).map_err(|error| {
        laravel::Error::msg(format!(
            "Invalid Codex MCP server JSON for {name}: {error}"
        ))
    })?;
    Ok((
        parse_tool_filter(&value, "enabled_tools")?,
        parse_tool_filter(&value, "disabled_tools")?,
    ))
}

fn parse_tool_filter(value: &Value, field: &str) -> laravel::Result<Option<Vec<String>>> {
    match value.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                item.as_str().map(str::to_owned).ok_or_else(|| {
                    laravel::Error::msg(format!(
                        "Codex MCP server {field} contains a non-string entry"
                    ))
                })
            })
            .collect::<laravel::Result<Vec<_>>>()
            .map(Some),
        Some(_) => Err(laravel::Error::msg(format!(
            "Codex MCP server {field} is not an array"
        ))),
    }
}

fn apply_tool_filters(
    tools: &mut Vec<String>,
    enabled_tools: Option<&[String]>,
    disabled_tools: Option<&[String]>,
) {
    if let Some(enabled) = enabled_tools {
        tools.retain(|tool| enabled.iter().any(|allowed| allowed == tool));
    }
    if let Some(disabled) = disabled_tools {
        tools.retain(|tool| !disabled.iter().any(|blocked| blocked == tool));
    }
}

fn list_servers(codex: &Path, codex_home: &Path) -> laravel::Result<Vec<ServerDescriptor>> {
    let output = Command::new(codex)
        .args(["mcp", "list", "--json"])
        .env("CODEX_HOME", codex_home)
        .output()
        .map_err(|error| laravel::Error::msg(format!("Could not list Codex MCP servers: {error}")))?;
    if !output.status.success() {
        return Err(laravel::Error::msg(format!(
            "Codex MCP server listing failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    let values: Vec<Value> = serde_json::from_slice(&output.stdout)
        .map_err(|error| laravel::Error::msg(format!("Invalid Codex MCP server list JSON: {error}")))?;
    Ok(values
        .into_iter()
        .filter_map(|value| {
            let name = value.get("name")?.as_str()?.to_owned();
            if !is_valid_server_name(&name) {
                return None;
            }
            Some(ServerDescriptor {
                name,
                enabled: value.get("enabled").and_then(Value::as_bool).unwrap_or(true),
                startup_timeout_sec: value
                    .get("startup_timeout_sec")
                    .and_then(Value::as_f64)
                    .unwrap_or(30.0),
                transport: value.get("transport").cloned().unwrap_or(Value::Null),
            })
        })
        .collect())
}

async fn probe_transport(
    transport: Value,
    timeout: Duration,
    environment: Option<std::sync::Arc<BTreeMap<String, String>>>,
    codex_home: std::path::PathBuf,
    server_name: String,
) -> Result<Vec<String>, String> {
    match tokio::time::timeout(
        timeout,
        probe_transport_inner(transport, environment, codex_home, server_name),
    )
    .await
    {
        Ok(outcome) => outcome,
        Err(_) => Err(format!("probe timed out after {}s", timeout.as_secs())),
    }
}

fn environment_value(
    environment: Option<&BTreeMap<String, String>>,
    key: &str,
) -> Option<String> {
    match environment {
        Some(values) => values.get(key).cloned(),
        None => std::env::var(key).ok(),
    }
}

async fn probe_transport_inner(
    transport: Value,
    environment: Option<std::sync::Arc<BTreeMap<String, String>>>,
    codex_home: std::path::PathBuf,
    server_name: String,
) -> Result<Vec<String>, String> {
    let kind = transport
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| "transport has no type".to_owned())?;
    match kind {
        "stdio" => probe_stdio(&transport, environment.as_deref()).await,
        "streamable_http" => {
            probe_streamable_http(&transport, environment.as_deref(), &codex_home, &server_name)
                .await
        }
        other => Err(format!("unsupported MCP transport type {other:?}")),
    }
}

async fn probe_stdio(
    transport: &Value,
    environment: Option<&BTreeMap<String, String>>,
) -> Result<Vec<String>, String> {
    let command = transport
        .get("command")
        .and_then(Value::as_str)
        .ok_or_else(|| "stdio transport has no command".to_owned())?;
    let mut process = tokio::process::Command::new(command);
    if let Some(args) = transport.get("args").and_then(Value::as_array) {
        for argument in args {
            let argument = argument
                .as_str()
                .ok_or_else(|| "stdio transport contains a non-string argument".to_owned())?;
            process.arg(argument);
        }
    }
    if let Some(values) = environment {
        process.env_clear();
        process.envs(values);
    }
    if let Some(environment) = transport.get("env").and_then(Value::as_object) {
        for (key, value) in environment {
            if let Some(value) = value.as_str() {
                process.env(key, value);
            }
        }
    }
    if let Some(environment_variables) = transport.get("env_vars").and_then(Value::as_array) {
        for variable in environment_variables {
            let key = variable
                .as_str()
                .ok_or_else(|| "stdio transport contains a non-string env_vars entry".to_owned())?;
            let value = environment_value(environment, key)
                .ok_or_else(|| format!("environment variable {key} is not set for the server probe"))?;
            process.env(key, value);
        }
    }
    if let Some(cwd) = transport.get("cwd").and_then(Value::as_str) {
        process.current_dir(cwd);
    }
    process
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let child = TokioChildProcess::new(process)
        .map_err(|error| format!("could not start stdio server: {error}"))?;
    let client = ClientConfig::default()
        .with_protocol_version(ProtocolVersion::LATEST_WITH_INITIALIZE)
        .serve(child)
        .await
        .map_err(|error| format!("initialize failed: {error}"))?;
    let tools = client
        .list_all_tools()
        .await
        .map_err(|error| format!("tools/list failed: {error}"))?;
    validate_web_tool_contract(&tools)?;
    let names = tools.into_iter().map(|tool| tool.name.to_string()).collect();
    let _ = client.cancel().await;
    Ok(names)
}

async fn probe_streamable_http(
    transport: &Value,
    environment: Option<&BTreeMap<String, String>>,
    codex_home: &Path,
    server_name: &str,
) -> Result<Vec<String>, String> {
    let url = transport
        .get("url")
        .and_then(Value::as_str)
        .ok_or_else(|| "streamable_http transport has no URL".to_owned())?;
    let helper_headers = if transport
        .get("http_headers_helper")
        .is_some_and(|value| !value.is_null())
    {
        Some(
            run_http_headers_helper(codex_home, server_name, transport, environment).await?,
        )
    } else {
        None
    };
    let mut config = StreamableHttpClientTransportConfig::with_uri(url.to_owned());
    if let Some(variable) = transport
        .get("bearer_token_env_var")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
    {
        let token = environment_value(environment, variable)
            .ok_or_else(|| format!("bearer token environment variable {variable} is not set"))?;
        config.auth_header = Some(format!("Bearer {token}"));
    }
    if let Some(headers) = transport.get("http_headers").and_then(Value::as_object) {
        for (name, value) in headers {
            let value = value
                .as_str()
                .ok_or_else(|| format!("HTTP header {name} is not a string"))?;
            let header_name = HeaderName::from_bytes(name.as_bytes())
                .map_err(|error| format!("invalid HTTP header name {name}: {error}"))?;
            let header_value = HeaderValue::from_str(value)
                .map_err(|error| format!("invalid HTTP header value for {name}: {error}"))?;
            config.custom_headers.insert(header_name, header_value);
        }
    }
    if let Some(headers) = transport.get("env_http_headers").and_then(Value::as_object) {
        for (name, variable) in headers {
            let variable = variable
                .as_str()
                .ok_or_else(|| format!("HTTP header {name} environment variable is not a string"))?;
            let value = environment_value(environment, variable)
                .ok_or_else(|| format!("HTTP header environment variable {variable} is not set"))?;
            let header_name = HeaderName::from_bytes(name.as_bytes())
                .map_err(|error| format!("invalid HTTP header name {name}: {error}"))?;
            let header_value = HeaderValue::from_str(&value)
                .map_err(|error| format!("invalid HTTP header value for {name}: {error}"))?;
            config.custom_headers.insert(header_name, header_value);
        }
    }
    if let Some(headers) = helper_headers {
        let explicit_authorization = config.auth_header.is_some()
            || config
                .custom_headers
                .keys()
                .any(|name| name == http::header::AUTHORIZATION);
        for (name, value) in headers.iter() {
            if name == &http::header::AUTHORIZATION && explicit_authorization {
                continue;
            }
            config.custom_headers.insert(name.clone(), value.clone());
        }
    }
    let transport = StreamableHttpClientTransport::from_config(config);
    let client = ClientConfig::default()
        .with_protocol_version(ProtocolVersion::LATEST_WITH_INITIALIZE)
        .serve(transport)
        .await
        .map_err(|error| format!("initialize failed: {error}"))?;
    let tools = client
        .list_all_tools()
        .await
        .map_err(|error| format!("tools/list failed: {error}"))?;
    validate_web_tool_contract(&tools)?;
    let names = tools.into_iter().map(|tool| tool.name.to_string()).collect();
    let _ = client.cancel().await;
    Ok(names)
}

fn validate_web_tool_contract(tools: &[rmcp::model::Tool]) -> Result<(), String> {
    let contract: &[(&str, &[&str])] = &[
        ("scraping_browser_navigate", &["url"]),
        ("scraping_browser_get_text", &[]),
        ("scraping_browser_network_requests", &[]),
        ("web_fetch", &["url", "format"]),
    ];
    for (tool_name, required_properties) in contract {
        let Some(tool) = tools.iter().find(|tool| tool.name == *tool_name) else {
            continue;
        };
        let properties = tool
            .input_schema
            .get("properties")
            .and_then(Value::as_object);
        for field in *required_properties {
            if !properties.is_some_and(|properties| properties.contains_key(*field)) {
                return Err(format!(
                    "tool {tool_name} input schema is missing `{field}`, required by the web/browser MCP contract"
                ));
            }
        }
    }
    Ok(())
}

const HELPER_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_HELPER_OUTPUT_BYTES: usize = 64 * 1024;
const DEFAULT_HELPER_ENV_VARS: &[&str] = &[
    "HOME",
    "LOGNAME",
    "PATH",
    "SHELL",
    "USER",
    "__CF_USER_TEXT_ENCODING",
    "LANG",
    "LC_ALL",
    "TERM",
    "TMPDIR",
    "TZ",
];
const RESERVED_HELPER_HEADERS: &[&str] = &[
    "accept",
    "connection",
    "content-encoding",
    "content-length",
    "content-type",
    "host",
    "keep-alive",
    "last-event-id",
    "mcp-protocol-version",
    "mcp-session-id",
    "origin",
    "proxy-connection",
    "referer",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
];

async fn run_http_headers_helper(
    codex_home: &Path,
    server_name: &str,
    transport: &Value,
    environment: Option<&BTreeMap<String, String>>,
) -> Result<http::HeaderMap, String> {
    let command = helper_command_from_config(codex_home, server_name)?;
    let env_vars = helper_environment_variables(transport)?;
    let mut process = if env_vars.is_empty() {
        let mut process = tokio::process::Command::new("sh");
        process.arg("-c").arg(&command);
        process
    } else {
        if !Path::new(&command).is_absolute() {
            return Err(format!(
                "MCP HTTP headers helper for {server_name} with http_headers_helper_env_vars requires an absolute executable path"
            ));
        }
        tokio::process::Command::new(&command)
    };
    process.env_clear();
    for key in DEFAULT_HELPER_ENV_VARS
        .iter()
        .copied()
        .chain(env_vars.iter().map(String::as_str))
    {
        if let Some(value) = environment_value(environment, key) {
            process.env(key, value);
        }
    }
    process
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let output = tokio::time::timeout(HELPER_TIMEOUT, process.output())
        .await
        .map_err(|_| "MCP HTTP headers helper timed out after 10 seconds".to_owned())?
        .map_err(|error| format!("MCP HTTP headers helper failed to start: {error}"))?;
    if output.stdout.len() > MAX_HELPER_OUTPUT_BYTES {
        return Err("MCP HTTP headers helper output exceeds 64 KiB".to_owned());
    }
    if !output.status.success() {
        return Err(format!(
            "MCP HTTP headers helper exited with status {}",
            output.status
        ));
    }
    parse_helper_headers(&output.stdout)
}

fn helper_command_from_config(codex_home: &Path, server_name: &str) -> Result<String, String> {
    let path = codex_home.join("config.toml");
    let contents = std::fs::read_to_string(&path)
        .map_err(|error| format!("could not read Codex config {}: {error}", path.display()))?;
    helper_command_from_contents(&contents, &path, server_name)
}

fn helper_command_from_contents(
    contents: &str,
    path: &Path,
    server_name: &str,
) -> Result<String, String> {
    let value: toml::Value = toml::from_str(contents)
        .map_err(|error| format!("could not parse Codex config {}: {error}", path.display()))?;
    let command = value
        .get("mcp_servers")
        .and_then(|servers| servers.get(server_name))
        .and_then(|server| server.get("http_headers_helper"));
    match command {
        Some(toml::Value::String(command)) if !command.trim().is_empty() => Ok(command.clone()),
        Some(toml::Value::String(_)) => {
            Err("MCP HTTP headers helper command must not be empty".to_owned())
        }
        Some(_) => Err("MCP HTTP headers helper command is not a string".to_owned()),
        None => Err(format!(
            "MCP server {server_name} uses an HTTP headers helper, but its command could not be read from {}",
            path.display()
        )),
    }
}

fn helper_environment_variables(transport: &Value) -> Result<Vec<String>, String> {
    match transport.get("http_headers_helper_env_vars") {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                item.as_str()
                    .filter(|name| !name.is_empty() && !name.contains(['=', '\0']))
                    .map(str::to_owned)
                    .ok_or_else(|| {
                        "MCP HTTP headers helper env vars must be valid environment variable names"
                            .to_owned()
                    })
            })
            .collect(),
        Some(_) => Err(
            "MCP HTTP headers helper env vars must be a list of environment variable names"
                .to_owned(),
        ),
    }
}

struct HeaderEntries;

impl<'de> Visitor<'de> for HeaderEntries {
    type Value = Vec<(String, String)>;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a JSON object of string header names and values")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut entries = Vec::new();
        while let Some(entry) = map.next_entry()? {
            entries.push(entry);
        }
        Ok(entries)
    }
}

fn parse_helper_headers(output: &[u8]) -> Result<http::HeaderMap, String> {
    let text = std::str::from_utf8(output)
        .map_err(|_| "MCP HTTP headers helper wrote non-UTF-8 data".to_owned())?;
    let mut deserializer = serde_json::Deserializer::from_str(text.trim());
    let entries = deserializer
        .deserialize_map(HeaderEntries)
        .and_then(|entries| {
            deserializer.end()?;
            Ok(entries)
        })
        .map_err(|_| "MCP HTTP headers helper must output a JSON object of strings".to_owned())?;
    let mut parsed = http::HeaderMap::new();
    for (name, value) in entries {
        let name = HeaderName::from_bytes(name.as_bytes())
            .map_err(|_| "MCP HTTP headers helper returned an invalid header name".to_owned())?;
        let value = HeaderValue::from_str(&value)
            .map_err(|_| "MCP HTTP headers helper returned an invalid header value".to_owned())?;
        if RESERVED_HELPER_HEADERS
            .iter()
            .any(|reserved| name.as_str() == *reserved)
        {
            return Err("MCP HTTP headers helper returned a reserved header".to_owned());
        }
        if parsed.insert(name, value).is_some() {
            return Err("MCP HTTP headers helper returned duplicate header names".to_owned());
        }
    }
    Ok(parsed)
}

#[cfg(test)]
mod tests {
    use super::{
        ProbedServers, apply_tool_filters, helper_command_from_contents,
        helper_environment_variables, parse_helper_headers, parse_tool_filter,
        required_config_problems, validate_web_tool_contract,
    };
    use crate::mcp_config::{
        ENV_IMMUNEFI_SERVER, ENV_KNOWLEDGE_SERVER, ENV_WEB_SERVER, McpServers,
    };
    use std::collections::BTreeMap;
    use std::path::Path;

    fn tools(names: &[&str]) -> Result<Vec<String>, String> {
        Ok(names.iter().map(|name| (*name).to_owned()).collect())
    }

    fn web_tools() -> Result<Vec<String>, String> {
        tools(&[
            "scraping_browser_navigate",
            "scraping_browser_get_text",
            "scraping_browser_network_requests",
            "web_fetch",
        ])
    }

    fn immunefi_tools() -> Result<Vec<String>, String> {
        tools(&[
            "get_all_project_ids",
            "search_program",
            "get_program_assets",
            "get_impacts",
        ])
    }

    fn probed(mut results: Vec<(&str, Result<Vec<String>, String>)>, disabled: &[&str]) -> ProbedServers {
        let mut map = BTreeMap::new();
        for (name, outcome) in results.drain(..) {
            map.insert(name.to_owned(), outcome);
        }
        ProbedServers {
            results: map,
            disabled: disabled.iter().map(|name| (*name).to_owned()).collect(),
        }
    }

    fn custom_servers() -> McpServers {
        McpServers {
            web: "rooth".to_owned(),
            immunefi: "custom-immunefi".to_owned(),
            knowledge: "another-knowledge".to_owned(),
        }
    }

    #[test]
    fn resolves_capabilities_by_tool_contract_not_server_name() {
        let report = probed(
            vec![
                ("rooth", web_tools()),
                ("custom-immunefi", immunefi_tools()),
                ("another-knowledge", tools(&["search_knowledge"])),
            ],
            &[],
        );

        let resolved = report.resolve().expect("capabilities should resolve");
        assert_eq!(resolved.web, "rooth");
        assert_eq!(resolved.immunefi, "custom-immunefi");
        assert_eq!(resolved.knowledge, "another-knowledge");
    }

    #[test]
    fn rejects_missing_capability_with_diagnostics() {
        let report = probed(
            vec![("rooth", tools(&["web_fetch", "search_engine"]))],
            &[],
        );
        let error = report.resolve().expect_err("web capability is incomplete");
        let message = error.to_string();
        assert!(message.contains("rooth: missing"));
        assert!(message.contains("scraping_browser_navigate"));
    }

    #[test]
    fn rejects_ambiguous_capability_providers() {
        let report = probed(
            vec![("first", web_tools()), ("second", web_tools())],
            &[],
        );
        let error = report.resolve().expect_err("ambiguity must fail");
        let message = error.to_string();
        assert!(message.contains("Multiple enabled Codex MCP servers"));
        assert!(message.contains("first"));
        assert!(message.contains("second"));
    }

    #[test]
    fn detects_when_a_managed_capability_needs_a_bundled_server() {
        let report = probed(
            vec![("rooth", web_tools())],
            &[],
        );
        assert!(report.missing(ENV_IMMUNEFI_SERVER));
        assert!(report.missing(ENV_KNOWLEDGE_SERVER));
        assert!(!report.missing(ENV_WEB_SERVER));
    }

    #[test]
    fn skips_bundled_server_when_custom_provider_already_exists() {
        let report = probed(
            vec![
                ("rooth", web_tools()),
                ("custom-immunefi", immunefi_tools()),
                ("another-knowledge", tools(&["search_knowledge"])),
            ],
            &[],
        );
        assert!(!report.missing(ENV_IMMUNEFI_SERVER));
        assert!(!report.missing(ENV_KNOWLEDGE_SERVER));
        assert!(!report.missing(ENV_WEB_SERVER));
    }

    #[test]
    fn ambiguity_check_detects_duplicate_custom_providers() {
        let report = probed(
            vec![
                ("custom-a", immunefi_tools()),
                ("custom-b", immunefi_tools()),
            ],
            &[],
        );
        let error = report
            .ensure_unambiguous(ENV_IMMUNEFI_SERVER)
            .expect_err("duplicate providers must fail");
        let message = error.to_string();
        assert!(message.contains("custom-a"));
        assert!(message.contains("custom-b"));
    }

    #[test]
    fn verifies_mapped_servers_still_have_their_tools() {
        let report = probed(
            vec![
                ("rooth", web_tools()),
                ("custom-immunefi", immunefi_tools()),
                ("another-knowledge", tools(&["search_knowledge"])),
            ],
            &[],
        );
        report
            .verify_required(&custom_servers())
            .expect("mapped servers should pass preflight");
    }

    #[test]
    fn preflight_rejects_a_removed_mapped_server() {
        let report = probed(
            vec![
                ("rooth", web_tools()),
                ("another-knowledge", tools(&["search_knowledge"])),
            ],
            &[],
        );
        let error = report
            .verify_required(&custom_servers())
            .expect_err("removed server must fail preflight");
        let message = error.to_string();
        assert!(message.contains("custom-immunefi"));
        assert!(message.contains("no longer configured"));
    }

    #[test]
    fn preflight_rejects_a_disabled_mapped_server() {
        let report = probed(
            vec![
                ("custom-immunefi", immunefi_tools()),
                ("another-knowledge", tools(&["search_knowledge"])),
            ],
            &["rooth"],
        );
        let error = report
            .verify_required(&custom_servers())
            .expect_err("disabled server must fail preflight");
        let message = error.to_string();
        assert!(message.contains("rooth"));
        assert!(message.contains("disabled"));
    }

    #[test]
    fn preflight_rejects_a_same_named_server_with_wrong_tools() {
        let report = probed(
            vec![
                ("rooth", tools(&["web_fetch"])),
                ("custom-immunefi", immunefi_tools()),
                ("another-knowledge", tools(&["search_knowledge"])),
            ],
            &[],
        );
        let error = report
            .verify_required(&custom_servers())
            .expect_err("wrong tools must fail preflight");
        let message = error.to_string();
        assert!(message.contains("rooth"));
        assert!(message.contains("scraping_browser_navigate"));
    }

    #[test]
    fn preflight_rejects_a_failed_probe_of_a_mapped_server() {
        let report = probed(
            vec![
                ("rooth", Err("initialize failed: connection refused".to_owned())),
                ("custom-immunefi", immunefi_tools()),
                ("another-knowledge", tools(&["search_knowledge"])),
            ],
            &[],
        );
        let error = report
            .verify_required(&custom_servers())
            .expect_err("failed probe must fail preflight");
        let message = error.to_string();
        assert!(message.contains("rooth"));
        assert!(message.contains("failed its preflight probe"));
    }

    #[test]
    fn config_preflight_accepts_required_and_approval_settings() {
        let config = "[mcp_servers.rooth]\nrequired = true\ndefault_tools_approval_mode = \"approve\"\nurl = \"https://example.invalid\"\n\n[mcp_servers.custom-immunefi]\nrequired = true\ndefault_tools_approval_mode = \"approve\"\ncommand = \"/bin/true\"\n\n[mcp_servers.another-knowledge]\nrequired = true\ndefault_tools_approval_mode = \"approve\"\ncommand = \"/bin/true\"\n";
        assert!(
            required_config_problems(config, &custom_servers()).is_empty(),
            "valid required settings should pass"
        );
    }

    #[test]
    fn config_preflight_rejects_missing_required_or_approval_settings() {
        let config = "[mcp_servers.rooth]\nrequired = false\nurl = \"https://example.invalid\"\n\n[mcp_servers.custom-immunefi]\nrequired = true\ndefault_tools_approval_mode = \"approve\"\ncommand = \"/bin/true\"\n\n[mcp_servers.another-knowledge]\nrequired = true\ndefault_tools_approval_mode = \"approve\"\ncommand = \"/bin/true\"\n";
        let problems = required_config_problems(config, &custom_servers());
        assert!(
            problems.iter().any(|problem| problem.contains("rooth") && problem.contains("required")),
            "wrong required value should be reported: {problems:?}"
        );
        assert!(
            problems.iter().any(|problem| problem.contains("rooth") && problem.contains("default_tools_approval_mode")),
            "missing approval mode should be reported: {problems:?}"
        );
    }

    #[test]
    fn config_preflight_accepts_properly_quoted_dotted_names() {
        let servers = McpServers {
            web: "a.b".to_owned(),
            immunefi: "custom-immunefi".to_owned(),
            knowledge: "another-knowledge".to_owned(),
        };
        let config = "[mcp_servers.\"a.b\"]\nrequired = true\ndefault_tools_approval_mode = \"approve\"\ncommand = \"/bin/true\"\n\n[mcp_servers.custom-immunefi]\nrequired = true\ndefault_tools_approval_mode = \"approve\"\ncommand = \"/bin/true\"\n\n[mcp_servers.another-knowledge]\nrequired = true\ndefault_tools_approval_mode = \"approve\"\ncommand = \"/bin/true\"\n";
        assert!(required_config_problems(config, &servers).is_empty());
    }

    fn tool(name: &str, properties: serde_json::Value) -> rmcp::model::Tool {
        serde_json::from_value(serde_json::json!({
            "name": name,
            "inputSchema": {
                "type": "object",
                "properties": properties
            }
        }))
        .expect("tool definition")
    }

    #[test]
    fn validates_required_web_tool_input_contract() {
        let valid = vec![
            tool("scraping_browser_navigate", serde_json::json!({"url": {"type": "string"}})),
            tool("web_fetch", serde_json::json!({"url": {"type": "string"}, "format": {"type": "string"}})),
        ];
        assert!(validate_web_tool_contract(&valid).is_ok());
        let missing_format = vec![
            tool("web_fetch", serde_json::json!({"url": {"type": "string"}})),
        ];
        let error = validate_web_tool_contract(&missing_format).unwrap_err();
        assert!(error.contains("format"));
        let unrelated = vec![tool("search_knowledge", serde_json::json!({"query": {"type": "string"}}))];
        assert!(validate_web_tool_contract(&unrelated).is_ok());
    }

    #[test]
    fn parses_http_header_helper_json_and_rejects_invalid_output() {
        let headers = parse_helper_headers(br#"{"X-Api-Key":"abc","Proxy-Authorization":"Bearer x"}"#)
            .expect("valid helper headers");
        assert_eq!(headers.get("x-api-key").unwrap(), "abc");
        assert_eq!(headers.get("proxy-authorization").unwrap(), "Bearer x");
        assert!(parse_helper_headers(b"not-json").is_err());
        assert!(parse_helper_headers(br#"["not","object"]"#).is_err());
        assert!(parse_helper_headers(br#"{"X-A":"1","X-A":"2"}"#).is_err());
        assert!(parse_helper_headers(br#"{"Host":"example.com"}"#).is_err());
        assert!(parse_helper_headers(br#"{"Bad Header":"x"}"#).is_err());
    }

    #[test]
    fn reads_helper_command_from_quoted_dotted_server_table() {
        let config = "[mcp_servers.\"a.b\"]\nhttp_headers_helper = \"printf '{\\\"X\\\":\\\"1\\\"}'\"\n";
        let command = helper_command_from_contents(
            config,
            Path::new("config.toml"),
            "a.b",
        )
        .expect("helper command");
        assert_eq!(command, "printf '{\"X\":\"1\"}'");
        assert!(helper_command_from_contents(config, Path::new("config.toml"), "missing").is_err());
    }

    #[test]
    fn parses_helper_environment_variable_grants() {
        let value = serde_json::json!({
            "http_headers_helper_env_vars": ["TOKEN", "REGION"]
        });
        assert_eq!(
            helper_environment_variables(&value).unwrap(),
            vec!["TOKEN".to_owned(), "REGION".to_owned()]
        );
        let invalid = serde_json::json!({"http_headers_helper_env_vars": ["A=B"]});
        assert!(helper_environment_variables(&invalid).is_err());
    }

    #[test]
    fn parse_tool_filter_distinguishes_null_and_empty_arrays() {
        let null_value = serde_json::json!({"enabled_tools": null});
        assert_eq!(
            parse_tool_filter(&null_value, "enabled_tools").unwrap(),
            None
        );
        let array_value = serde_json::json!({"disabled_tools": []});
        assert_eq!(
            parse_tool_filter(&array_value, "disabled_tools").unwrap(),
            Some(Vec::new())
        );
        let invalid_value = serde_json::json!({"enabled_tools": "web_fetch"});
        assert!(parse_tool_filter(&invalid_value, "enabled_tools").is_err());
    }

    #[test]
    fn applies_enabled_and_disabled_tool_filters_like_codex() {
        let mut tools = vec![
            "web_fetch".to_owned(),
            "scraping_browser_navigate".to_owned(),
            "get_impacts".to_owned(),
        ];
        apply_tool_filters(
            &mut tools,
            Some(&["web_fetch".to_owned(), "get_impacts".to_owned()]),
            Some(&["get_impacts".to_owned()]),
        );
        assert_eq!(tools, vec!["web_fetch".to_owned()]);
    }

    #[test]
    fn empty_enabled_tools_filters_out_every_tool() {
        let mut tools = vec!["search_knowledge".to_owned()];
        apply_tool_filters(&mut tools, Some(&[]), None);
        assert!(tools.is_empty());
    }

    #[test]
    fn config_preflight_rejects_missing_mapped_table() {
        let config = "[mcp_servers.custom-immunefi]\nrequired = true\ndefault_tools_approval_mode = \"approve\"\n\n[mcp_servers.another-knowledge]\nrequired = true\ndefault_tools_approval_mode = \"approve\"\n";
        let problems = required_config_problems(config, &custom_servers());
        assert!(
            problems
                .iter()
                .any(|problem| problem.contains("rooth") && problem.contains("no [mcp_servers.rooth] table")),
            "missing table should be reported: {problems:?}"
        );
    }
}
