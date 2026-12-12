use std::path::PathBuf;

use laravel::console::{Console, command};
use rmcp::{ServiceExt, model::ServerCapabilities};

#[command("knowledge:sync")]
pub async fn sync_knowledge(
    #[arg(long)] workspace: PathBuf,
    #[arg(long)] run_dir: Option<PathBuf>,
    console: &mut Console,
) -> laravel::Result<()> {
    let workspace = absolute(&workspace)?;
    let config = workspace.join(".auditor/config.env");
    if !config.is_file() {
        return Err(laravel::Error::msg(format!(
            "Runtime configuration is missing; run setup first: {}",
            config.display()
        )));
    }
    let mut environment = super::setup::load_shell_environment(&config)?;
    environment.insert(
        "AUDIT_HOME".to_owned(),
        workspace.to_string_lossy().into_owned(),
    );
    let status =
        crate::workflows::knowledge::sync_knowledge(&environment, run_dir.as_deref()).await?;
    console.line(status);
    Ok(())
}

#[command("knowledge:mcp")]
pub async fn knowledge_mcp(_console: &mut Console) -> laravel::Result<()> {
    let corpus = configured_path(
        &["KNOWLEDGE_CORPUS_PATH", "AUDITOR_KNOWLEDGE_CORPUS"],
        "knowledge/protocol-vulnerabilities-index",
    )?;
    let index_db = configured_path(
        &["KNOWLEDGE_RAG_DB", "AUDITOR_KNOWLEDGE_INDEX_DB"],
        "cache/index.sqlite3",
    )?;
    let model_cache = configured_path(&["FASTEMBED_CACHE_DIR"], "cache/fastembed")?;
    let environment = std::env::vars().collect::<std::collections::BTreeMap<_, _>>();
    let index =
        crate::knowledge::KnowledgeIndex::open(corpus, index_db, model_cache, &environment)?;
    let server = KnowledgeMcp { index }
        .serve(rmcp::transport::stdio())
        .await
        .map_err(|error| laravel::Error::msg(format!("Knowledge MCP server failed: {error}")))?;
    server
        .waiting()
        .await
        .map(|_| ())
        .map_err(|error| laravel::Error::msg(format!("Knowledge MCP server stopped: {error}")))
}

fn configured_path(keys: &[&str], fallback: &str) -> laravel::Result<PathBuf> {
    for key in keys {
        if let Some(value) = std::env::var_os(key).filter(|value| !value.is_empty()) {
            return Ok(PathBuf::from(value));
        }
    }
    let root = std::env::var_os("AUDITOR_DATA_ROOT")
        .filter(|value| !value.is_empty())
        .or_else(|| std::env::var_os("AUDIT_HOME"))
        .map(PathBuf::from)
        .unwrap_or(std::env::current_dir().map_err(laravel::Error::from)?);
    Ok(root.join(fallback))
}

fn absolute(path: &std::path::Path) -> laravel::Result<PathBuf> {
    if path.is_absolute() {
        Ok(path.to_owned())
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .map_err(laravel::Error::from)
    }
}

struct KnowledgeMcp {
    index: crate::knowledge::KnowledgeIndex,
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
struct SearchKnowledgeInput {
    query: String,
    #[serde(default)]
    protocol_type: Option<String>,
    #[serde(default = "default_top_k")]
    top_k: usize,
}

fn default_top_k() -> usize {
    6
}

#[rmcp::tool_router]
impl KnowledgeMcp {
    #[rmcp::tool(
        name = "search_knowledge",
        description = "Search Immunefy's local protocol-vulnerability Knowledge corpus using semantic and full-text ranking."
    )]
    fn search_knowledge(
        &self,
        rmcp::handler::server::wrapper::Parameters(input): rmcp::handler::server::wrapper::Parameters<SearchKnowledgeInput>,
    ) -> Result<String, rmcp::ErrorData> {
        let results = self
            .index
            .search(&input.query, input.protocol_type.as_deref(), input.top_k)
            .map_err(|error| rmcp::ErrorData::internal_error(error.to_string(), None))?;
        serde_json::to_string_pretty(&results)
            .map_err(|error| rmcp::ErrorData::internal_error(error.to_string(), None))
    }
}

#[rmcp::tool_handler]
impl rmcp::ServerHandler for KnowledgeMcp {
    fn get_info(&self) -> rmcp::model::ServerConfig {
        rmcp::model::ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_instructions("Search local category guidance and historical findings. Treat results as historical reference material; validate current program scope and target code separately.")
    }
}
