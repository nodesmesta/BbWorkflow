use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::models::Protocol;
use laravel::model::{create, update};
use laravel::process::Process;
use laravel::queue::Queueable;
use laravel::workflow::{Run, workflow};
use serde::{Deserialize, Serialize};

#[derive(Queueable)]
pub struct DiscoverProtocolWorkflow {
    pub workspace: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct DiscoveryCandidate {
    project_id: String,
    name: String,
    program_url: String,
    scope_url: String,
    checked_at: String,
    rationale: String,
    evidence: Vec<String>,
}

const DISCOVERY_OUTPUT_SCHEMA: &str = r#"{
  "type": "object",
  "additionalProperties": false,
  "required": ["project_id", "name", "program_url", "scope_url", "checked_at", "rationale", "evidence"],
  "properties": {
    "project_id": {"type": "string", "minLength": 1},
    "name": {"type": "string", "minLength": 1},
    "program_url": {"type": "string", "minLength": 1},
    "scope_url": {"type": "string", "minLength": 1},
    "checked_at": {"type": "string", "minLength": 1},
    "rationale": {"type": "string", "minLength": 1},
    "evidence": {"type": "array", "minItems": 1, "items": {"type": "string", "minLength": 1}}
  }
}"#;

#[workflow(name = "immunefy.discover-protocol")]
impl DiscoverProtocolWorkflow {
    async fn handle(self, run: &Run) -> laravel::Result<()> {
        let _config_lock = crate::console::setup::runtime_config_read_lock(&self.workspace)?;
        let run_id = run.id().to_string();
        let candidate = run
            .step(
                "discover-actionable-protocol",
                discover_candidate(&self.workspace, &run_id),
            )
            .await?;
        run.set_attribute("project_id", &candidate.project_id);
        run.step(
            "activate-selected-protocol",
            activate_candidate(&self.workspace, candidate),
        )
        .await?;
        Ok(())
    }

    async fn failed(self, error: &laravel::Error) {
        tracing::error!(%error, "Immunefi protocol discovery workflow failed");
    }
}

async fn discover_candidate(
    workspace: &str,
    workflow_id: &str,
) -> laravel::Result<DiscoveryCandidate> {
    let workspace = PathBuf::from(workspace)
        .canonicalize()
        .map_err(laravel::Error::from)?;
    let servers = crate::mcp_config::McpServers::from_env()?;
    crate::workflows::ensure_required_mcp_servers_ready(&servers).await?;
    let auditor_dir = std::env::var("AUDITOR_DIR")
        .ok()
        .filter(|path| !path.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| workspace.join(".auditor"))
        .display()
        .to_string();
    let state_dir = safe_directory(&workspace.join("state"), &workspace, "state")?;
    let discovery_dir = safe_directory(&state_dir.join("discovery"), &state_dir, "discovery")?;
    let run_dir = safe_directory(
        &discovery_dir.join(workflow_id),
        &discovery_dir,
        "discovery run",
    )?;
    let prompt = format!(
        "You are selecting exactly one Immunefi smart-contract bounty for the next protocol-preparation phase.\n\n\
         Resolved MCP servers for this workspace: web/browser `{web}`, Immunefi `{immunefi}`, Knowledge `{knowledge}`. Use those servers for their capabilities; do not look for hardcoded server names.\n\n\
         Read {auditor_dir}/AGENTS.md, {auditor_dir}/agents/immunefi-orchestrator.toml, {auditor_dir}/agents/immunefi-scout.toml, {auditor_dir}/skills/immunefi-bugbounty-audit/SKILL.md, and {auditor_dir}/skills/brightdata-web-priority/SKILL.md. Use the resolved Immunefi MCP server `{immunefi}` to enumerate current project IDs and inspect candidate program details. Use the resolved web/browser MCP server `{web}` first for official public program and scope pages. Do not use a hardcoded project list. If an MCP, required agent, or current official source is unavailable, stop with an error instead of guessing.\n\n\
         Rank only currently active programs that have eligible smart-contract impacts, usable current scope/rules, and at least one actionable source mapping. Select the highest-ranked actionable candidate. This phase only discovers and selects; do not prepare a scope, clone repositories, audit code, run Pashov, create PoCs, or contact any program.\n\n\
         Return exactly one JSON object and no surrounding markdown with fields: project_id (stable official Immunefi ID), name, program_url, scope_url (official rules/scope URL), checked_at (UTC ISO-8601), rationale, evidence (array of direct official source URLs plus any MCP project URL). The URLs must be directly relevant to the selected candidate. Do not claim eligibility or freshness without evidence.\n",
        web = servers.web.as_str(),
        immunefi = servers.immunefi.as_str(),
        knowledge = servers.knowledge.as_str(),
    );
    let codex = std::env::var("AUDITOR_CODEX_BIN").unwrap_or_else(|_| "codex".to_owned());
    let output_path = run_dir.join("discovery-result.json");
    let output_path_string = output_path.to_string_lossy().into_owned();
    let schema_path = run_dir.join("discovery-output.schema.json");
    atomic_write(&schema_path, DISCOVERY_OUTPUT_SCHEMA.as_bytes())?;
    reject_symlink_or_non_file(&output_path)?;
    let schema_path_string = schema_path.to_string_lossy().into_owned();
    let run_dir_string = run_dir.to_string_lossy().into_owned();
    let workspace_string = workspace.to_string_lossy().into_owned();
    let result = Process::new([
        codex.as_str(),
        "exec",
        "-c",
        "approval_policy=\"never\"",
        "--sandbox",
        "read-only",
        "--skip-git-repo-check",
        "--json",
        "--cd",
        workspace_string.as_str(),
        "--add-dir",
        run_dir_string.as_str(),
        "--output-schema",
        schema_path_string.as_str(),
        "--output-last-message",
        output_path_string.as_str(),
        "-",
    ])
    .input(prompt)
    .timeout(std::time::Duration::from_secs(20 * 60))
    .run()
    .await?;
    let events = result.output().into_owned();
    let stderr = result.error_output().into_owned();
    atomic_write(&run_dir.join("codex-events.jsonl"), events.as_bytes())?;
    atomic_write(&run_dir.join("codex-stderr.log"), stderr.as_bytes())?;
    crate::workflows::ensure_required_mcp_servers_available(&stderr, &servers)?;
    result.ensure_successful()?;
    crate::workflows::ensure_no_approval_blocked_tools(&events)?;

    reject_symlink_or_non_file(&output_path)?;
    let response = fs::read_to_string(&output_path).map_err(laravel::Error::from)?;
    let candidate: DiscoveryCandidate = serde_json::from_str(&response).map_err(|error| {
        laravel::Error::msg(format!("Codex returned invalid discovery JSON: {error}"))
    })?;
    validate_candidate(&candidate)?;
    Ok(candidate)
}

async fn activate_candidate(workspace: &str, candidate: DiscoveryCandidate) -> laravel::Result<()> {
    let active_protocol_id = candidate.project_id.clone();
    laravel::db::transaction(async move |_tx| {
        let mut active = Protocol::query()
            .filter(Protocol::active.eq(true))
            .get()
            .await?;
        for protocol in &mut active {
            update!(protocol { active: false }).await?;
        }

        let existing = Protocol::query()
            .filter(Protocol::project_id.eq(candidate.project_id.as_str()))
            .first()
            .await?;
        let status = existing
            .as_ref()
            .map(|protocol| protocol.status.clone())
            .unwrap_or_else(|| "discovered".to_owned());
        let scope_checked_at = existing
            .as_ref()
            .and_then(|protocol| protocol.scope_checked_at);
        let blocker = existing
            .as_ref()
            .and_then(|protocol| protocol.blocker.clone());
        let checked_at = candidate
            .checked_at
            .parse::<laravel::time::Timestamp>()
            .map_err(|error| {
                laravel::Error::msg(format!("Invalid discovery timestamp: {error}"))
            })?;
        let evidence = serde_json::to_string(&candidate.evidence).map_err(laravel::Error::from)?;
        Protocol::update_or_create(
            Protocol::project_id.eq(candidate.project_id.as_str()),
            create!(Protocol {
                project_id: candidate.project_id.clone(),
                name: candidate.name.clone(),
                program_url: candidate.program_url.clone(),
                scope_url: Some(candidate.scope_url.clone()),
                status,
                active: true,
                scope_checked_at,
                discovered_at: Some(checked_at),
                discovery_rationale: Some(candidate.rationale.clone()),
                discovery_evidence_json: Some(evidence),
                blocker,
                ..
            }),
        )
        .await?;
        Ok(())
    })
    .await?;

    let workspace = PathBuf::from(workspace)
        .canonicalize()
        .map_err(laravel::Error::from)?;
    let state_dir = safe_directory(&workspace.join("state"), &workspace, "state")?;
    atomic_write(
        &state_dir.join("active-protocol"),
        format!("{active_protocol_id}\n").as_bytes(),
    )?;
    Ok(())
}

fn safe_directory(path: &Path, root: &Path, label: &str) -> laravel::Result<PathBuf> {
    if path.exists() {
        let metadata = fs::symlink_metadata(path).map_err(laravel::Error::from)?;
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err(laravel::Error::msg(format!(
                "{} must be a regular directory",
                label
            )));
        }
    } else {
        fs::create_dir(path).map_err(laravel::Error::from)?;
    }
    let canonical = path.canonicalize().map_err(laravel::Error::from)?;
    let canonical_root = root.canonicalize().map_err(laravel::Error::from)?;
    if !canonical.starts_with(&canonical_root) {
        return Err(laravel::Error::msg(format!(
            "{} resolves outside {}",
            label,
            canonical_root.display()
        )));
    }
    Ok(canonical)
}

fn reject_symlink_or_non_file(path: &Path) -> laravel::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => Err(
            laravel::Error::msg(format!("{} must be a regular file", path.display())),
        ),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(laravel::Error::from(error)),
    }
}

fn atomic_write(path: &Path, contents: &[u8]) -> laravel::Result<()> {
    reject_symlink_or_non_file(path)?;
    let parent = path
        .parent()
        .ok_or_else(|| laravel::Error::msg("Output file has no parent directory"))?;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| laravel::Error::msg("Output file has an invalid filename"))?;
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(laravel::Error::from)?
        .as_nanos();
    let temporary = parent.join(format!(".{name}.{}.{}.tmp", std::process::id(), nonce));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .map_err(laravel::Error::from)?;
    if let Err(error) = file.write_all(contents).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(&temporary);
        return Err(laravel::Error::from(error));
    }
    drop(file);
    fs::rename(temporary, path).map_err(laravel::Error::from)
}

fn validate_candidate(candidate: &DiscoveryCandidate) -> laravel::Result<()> {
    let safe_project_id = !candidate.project_id.is_empty()
        && candidate
            .project_id
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "._-".contains(character))
        && candidate
            .project_id
            .chars()
            .next()
            .is_some_and(|character| character.is_ascii_alphanumeric());
    if !safe_project_id || candidate.name.trim().is_empty() || candidate.rationale.trim().is_empty()
    {
        return Err(laravel::Error::msg(
            "Discovery candidate is missing a safe project ID, name, or rationale",
        ));
    }
    for url in [&candidate.program_url, &candidate.scope_url] {
        if !(url.starts_with("https://immunefi.com/")
            || url.starts_with("https://www.immunefi.com/"))
        {
            return Err(laravel::Error::msg(format!(
                "Discovery returned a non-Immunefi official URL: {url}"
            )));
        }
    }
    if candidate.evidence.is_empty()
        || candidate
            .evidence
            .iter()
            .any(|url| !url.starts_with("https://"))
    {
        return Err(laravel::Error::msg(
            "Discovery candidate must include direct HTTPS evidence URLs",
        ));
    }
    candidate
        .checked_at
        .parse::<laravel::time::Timestamp>()
        .map_err(|error| laravel::Error::msg(format!("Invalid discovery timestamp: {error}")))?;
    Ok(())
}
