use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use laravel::model::update;
use laravel::process::Process;
use laravel::queue::Queueable;
use laravel::time::Timestamp;
use laravel::workflow::{Run, workflow};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::models::{Asset, AuditRun, AuditUnit, Finding, Protocol, Repository};

#[derive(Queueable)]
pub struct AuditUnitWorkflow {
    pub audit_unit_id: i64,
    pub workspace: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct RunContext {
    protocol_id: String,
    unit_id: String,
    audit_unit_db_id: i64,
    official_asset_id: String,
    repository_slug: String,
    repository_url: String,
    commit: String,
    contract_path: String,
    contract_name: String,
    run_id: String,
    protocol_dir: String,
    unit_dir: String,
    repo_dir: String,
    worktree_dir: String,
    report_dir: String,
    report_file: String,
    report_draft: String,
    audit_run_id: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct ProcessOutcome {
    exit_code: Option<i32>,
}

#[workflow(name = "immunefy.audit-unit")]
impl AuditUnitWorkflow {
    async fn handle(self, run: &Run) -> laravel::Result<()> {
        let _config_lock = crate::console::setup::runtime_config_read_lock(&self.workspace)?;
        let run_id = run.id().to_string();
        run.set_attribute("audit_unit_id", self.audit_unit_id.to_string());
        let context = run
            .step(
                "claim-and-prepare",
                prepare_context(self.audit_unit_id, &self.workspace, &run_id),
            )
            .await?;

        run.set_attribute("unit_id", &context.unit_id);
        if crate::mcp_config::knowledge_provider_is_managed()? {
            run.set_attribute("phase", "knowledge-preflight");
            run.step(
                "record-knowledge-preflight-phase",
                update_run_phase(&context, "knowledge-preflight"),
            )
            .await?;
            run.step(
                "knowledge-preflight",
                knowledge_preflight(&self.workspace, &context),
            )
            .await?;
        }

        run.set_attribute("phase", "codex-audit");
        run.step(
            "record-codex-audit-phase",
            update_run_phase(&context, "codex-audit"),
        )
        .await?;
        let outcome = run
            .step("codex-audit", invoke_codex(&self.workspace, &context))
            .await?;

        run.set_attribute("phase", "validate-report");
        run.step(
            "record-validate-report-phase",
            update_run_phase(&context, "validate-report"),
        )
        .await?;
        run.step(
            "validate-report",
            finish_audit(self.audit_unit_id, &context, outcome),
        )
        .await?;

        Ok(())
    }

    async fn failed(self, error: &laravel::Error) {
        tracing::error!(audit_unit_id = self.audit_unit_id, %error, "Audit workflow failed");
    }
}

async fn prepare_context(
    audit_unit_id: i64,
    workspace: &str,
    workflow_id: &str,
) -> laravel::Result<RunContext> {
    let unit = AuditUnit::find_or_fail(audit_unit_id).await?;
    if unit.status == "done" || unit.status == "skipped" {
        return Err(laravel::Error::msg(format!(
            "Unit {} cannot run from status {}",
            unit.unit_id, unit.status
        )));
    }
    let asset = Asset::find_or_fail(unit.asset_id).await?;
    if asset.mapping_status != "verified" {
        return Err(laravel::Error::msg(format!(
            "Asset {} mapping is {}; expected verified",
            asset.official_asset_id, asset.mapping_status
        )));
    }
    let repository = Repository::find_or_fail(unit.repository_id).await?;
    if repository.status != "verified"
        || repository.revision != unit.commit
        || repository.head.as_deref() != Some(unit.commit.as_str())
    {
        return Err(laravel::Error::msg(format!(
            "Repository {} is not prepared and verified at the unit's pinned commit {}",
            repository.slug, unit.commit
        )));
    }
    if !is_commit_hash(&unit.commit) {
        return Err(laravel::Error::msg(
            "Audit unit does not reference a full immutable Git commit hash",
        ));
    }
    let protocol = Protocol::find_or_fail(unit.protocol_id).await?;
    if !is_path_segment(&protocol.project_id) || !is_path_segment(&asset.official_asset_id) {
        return Err(laravel::Error::msg(
            "Protocol or official asset ID is not a safe workspace path segment",
        ));
    }
    let workspace_root = PathBuf::from(workspace)
        .canonicalize()
        .map_err(laravel::Error::from)?;
    let protocols_dir = ensure_safe_directory(
        &workspace_root.join("protocols"),
        &workspace_root,
        "protocols",
    )?;
    let protocol_dir = ensure_safe_directory(
        &protocols_dir.join(&protocol.project_id),
        &protocols_dir,
        "protocol",
    )?;
    let repo_dir = protocol_dir.join("repos").join(&repository.slug);
    if !is_path_segment(&repository.slug) {
        return Err(laravel::Error::msg(
            "Repository slug is not a safe workspace path segment",
        ));
    }
    let canonical_protocol = protocol_dir.canonicalize().map_err(laravel::Error::from)?;
    let canonical_repo =
        ensure_safe_directory(&repo_dir, &canonical_protocol, "repository checkout")?;
    verify_checkout_root(&canonical_repo, &workspace_root).await?;

    let contract_path = Path::new(&unit.contract_path);
    if contract_path.is_absolute()
        || contract_path
            .components()
            .any(|part| !matches!(part, std::path::Component::Normal(_)))
        || contract_path.file_name().is_none()
    {
        return Err(laravel::Error::msg(
            "Contract path is unsafe or has no filename",
        ));
    }
    let run_id = workflow_id.to_owned();
    if !is_path_segment(&run_id) {
        return Err(laravel::Error::msg(
            "Workflow ID is not a safe path segment",
        ));
    }
    let runs_dir = ensure_safe_directory(&protocol_dir.join("runs"), &protocol_dir, "runs")?;
    let workflow_dir = ensure_safe_directory(&runs_dir.join(&run_id), &runs_dir, "workflow run")?;
    let unit_dir = ensure_safe_directory(
        &workflow_dir.join(format!("unit-{}", unit.id)),
        &workflow_dir,
        "audit unit run",
    )?;
    let worktree_dir = unit_dir.join("worktree");
    let reports_root =
        ensure_safe_directory(&protocol_dir.join("reports"), &protocol_dir, "reports")?;
    let asset_report_dir = ensure_safe_directory(
        &reports_root.join(&asset.official_asset_id),
        &reports_root,
        "asset reports",
    )?;
    let report_dir = ensure_safe_directory(
        &asset_report_dir.join(&unit.commit),
        &asset_report_dir,
        "commit reports",
    )?;
    let repository_report_dir = ensure_safe_directory(
        &report_dir.join(&repository.slug),
        &report_dir,
        "repository reports",
    )?;
    let report_relative = PathBuf::from(format!("{}.md", unit.contract_path));
    let mut report_parent = repository_report_dir.clone();
    if let Some(relative_parent) = report_relative.parent() {
        for component in relative_parent.components() {
            let std::path::Component::Normal(name) = component else {
                return Err(laravel::Error::msg("Contract report path is unsafe"));
            };
            report_parent = ensure_safe_directory(
                &report_parent.join(name),
                &repository_report_dir,
                "contract report directory",
            )?;
        }
    }
    let report_file = report_parent.join(
        report_relative
            .file_name()
            .ok_or_else(|| laravel::Error::msg("Contract path has no valid filename"))?,
    );
    let report_draft = unit_dir.join("report.md");

    let audit_run_id = format!("{}-{}", run_id, unit.id);
    let claim_workflow_id = workflow_id.to_owned();
    let claim_run_id = run_id.clone();
    let claim_audit_run_id = audit_run_id.clone();
    let claim_unit_dir = unit_dir.to_string_lossy().into_owned();
    laravel::db::transaction(async move |_tx| {
        let mut current = AuditUnit::find_or_fail(audit_unit_id).await?;
        let protocol = Protocol::find_or_fail(current.protocol_id).await?;
        if protocol.preparation_workflow_id.is_some()
            || matches!(
                protocol.status.as_str(),
                "preparing_scope" | "preparing_repositories"
            )
        {
            return Err(laravel::Error::msg(format!(
                "Protocol {} is being prepared; audit unit {} cannot claim a worktree yet",
                protocol.project_id, current.unit_id
            )));
        }
        let already_claimed = current.status == "in_progress"
            && current.active_workflow_id.as_deref() == Some(claim_workflow_id.as_str());
        if !already_claimed {
            let can_claim = matches!(current.status.as_str(), "pending" | "blocked")
                && current.active_workflow_id.is_none()
                || current.status == "in_progress" && current.active_workflow_id.is_none();
            if !can_claim {
                return Err(laravel::Error::msg(format!(
                    "Audit unit {} changed while it was being prepared (status: {}, active workflow: {}). It was not claimed.",
                    current.unit_id,
                    current.status,
                    current.active_workflow_id.as_deref().unwrap_or("none")
                )));
            }
        }
        if current.status == "done" || current.status == "skipped" {
            return Err(laravel::Error::msg(format!(
                "Audit unit {} cannot run from status {}",
                current.unit_id, current.status
            )));
        }
        let attempt = if already_claimed {
            current.attempts
        } else {
            current
                .attempts
                .checked_add(1)
                .ok_or_else(|| laravel::Error::msg("Audit attempt count overflow"))?
        };
        update!(current {
            status: "in_progress".to_owned(),
            status_source: "laravel".to_owned(),
            attempts: attempt,
            blocker: None::<String>,
            active_workflow_id: Some(claim_workflow_id)
        })
        .await?;
        AuditRun::update_or_create(
            AuditRun::run_id.eq(claim_audit_run_id.as_str()),
            laravel::model::create!(AuditRun {
                run_id: claim_audit_run_id,
                audit_unit_id: current.id,
                workflow_run_id: Some(claim_run_id),
                attempt,
                status: "in_progress".to_owned(),
                phase: "knowledge-preflight".to_owned(),
                run_path: claim_unit_dir,
                codex_exit_code: None::<i32>,
                error: None::<String>,
                started_at: laravel::now(),
                finished_at: None::<Timestamp>,
                ..
            }),
        )
        .await?;
        Ok(())
    })
    .await?;

    // A deterministic directory makes a replay after worker loss resume the same attempt.
    ensure_safe_directory(&unit_dir, &workflow_dir, "audit unit")?;
    if path_entry_exists(&worktree_dir) {
        ensure_safe_directory(&worktree_dir, &unit_dir, "audit worktree")?;
    } else {
        let result = Process::new([
            "git",
            "-C",
            &repo_dir.to_string_lossy(),
            "worktree",
            "add",
            "--detach",
            &worktree_dir.to_string_lossy(),
            &unit.commit,
        ])
        .timeout(std::time::Duration::from_secs(120))
        .run()
        .await?;
        result.ensure_successful()?;
    }
    let canonical_worktree = ensure_safe_directory(&worktree_dir, &unit_dir, "audit worktree")?;
    let head = Process::new([
        "git",
        "-C",
        &canonical_worktree.to_string_lossy(),
        "rev-parse",
        "HEAD",
    ])
    .run()
    .await?
    .ensure_successful()?;
    if head.output().trim() != unit.commit {
        return Err(laravel::Error::msg(format!(
            "Worktree HEAD {} does not match pinned commit {}",
            head.output().trim(),
            unit.commit
        )));
    }
    let contract_file = canonical_worktree.join(&unit.contract_path);
    let contract_metadata = fs::symlink_metadata(&contract_file).map_err(laravel::Error::from)?;
    if contract_metadata.file_type().is_symlink() || !contract_metadata.is_file() {
        return Err(laravel::Error::msg(format!(
            "Contract source {} is missing or is not a regular file in the pinned worktree",
            unit.contract_path
        )));
    }
    let canonical_contract = contract_file.canonicalize().map_err(laravel::Error::from)?;
    if !canonical_contract.starts_with(&canonical_worktree) {
        return Err(laravel::Error::msg(
            "Contract source resolves outside the pinned worktree",
        ));
    }

    Ok(RunContext {
        protocol_id: protocol.project_id,
        unit_id: unit.unit_id,
        audit_unit_db_id: unit.id,
        official_asset_id: asset.official_asset_id,
        repository_slug: repository.slug,
        repository_url: repository.url,
        commit: unit.commit,
        contract_path: unit.contract_path,
        contract_name: unit.contract_name,
        run_id,
        protocol_dir: protocol_dir.to_string_lossy().into_owned(),
        unit_dir: unit_dir.to_string_lossy().into_owned(),
        repo_dir: repo_dir.to_string_lossy().into_owned(),
        worktree_dir: worktree_dir.to_string_lossy().into_owned(),
        report_dir: report_dir.to_string_lossy().into_owned(),
        report_file: report_file.to_string_lossy().into_owned(),
        report_draft: report_draft.to_string_lossy().into_owned(),
        audit_run_id,
    })
}

async fn knowledge_preflight(workspace: &str, context: &RunContext) -> laravel::Result<()> {
    let mut environment = std::env::vars().collect::<std::collections::BTreeMap<_, _>>();
    environment.insert("AUDIT_HOME".to_owned(), workspace.to_owned());
    let status = match crate::workflows::knowledge::sync_knowledge(
        &environment,
        Some(Path::new(&context.unit_dir)),
    )
    .await
    {
        Ok(status) => status,
        Err(error) => {
            atomic_write(
                &Path::new(&context.unit_dir).join("knowledge-refresh.log"),
                error.to_string().as_bytes(),
            )?;
            return Err(error);
        }
    };
    atomic_write(
        &Path::new(&context.unit_dir).join("knowledge-refresh.log"),
        status.as_bytes(),
    )?;
    let status =
        fs::read_to_string(Path::new(&context.unit_dir).join("knowledge-source-status.md"))
            .map_err(laravel::Error::from)?;
    if !status.contains("Source sync: verified")
        || !status.contains("RAG index: verified against the synced corpus fingerprint")
    {
        return Err(laravel::Error::msg(
            "Knowledge preflight did not verify both source synchronization and the RAG index fingerprint",
        ));
    }
    Ok(())
}

async fn update_run_phase(context: &RunContext, phase: &str) -> laravel::Result<()> {
    if let Some(mut audit_run) = AuditRun::find(context.audit_run_id.as_str()).await? {
        update!(audit_run {
            phase: phase.to_owned()
        })
        .await?;
    }
    Ok(())
}

async fn ensure_audit_run_can_continue(context: &RunContext) -> laravel::Result<()> {
    let unit = AuditUnit::find_or_fail(context.audit_unit_db_id).await?;
    if unit.status == "done" || unit.status == "skipped" {
        return Err(laravel::Error::msg(format!(
            "Audit unit {} is already {}; workflow {} cannot continue",
            unit.unit_id, unit.status, context.run_id
        )));
    }
    if unit
        .active_workflow_id
        .as_deref()
        .is_some_and(|active_id| active_id != context.run_id)
    {
        return Err(laravel::Error::msg(format!(
            "Audit unit {} is owned by another workflow",
            unit.unit_id
        )));
    }
    Ok(())
}

async fn invoke_codex(workspace: &str, context: &RunContext) -> laravel::Result<ProcessOutcome> {
    ensure_audit_run_can_continue(context).await?;
    let servers = crate::mcp_config::McpServers::from_env()?;
    crate::workflows::ensure_required_mcp_servers_ready(&servers).await?;
    let knowledge_managed = crate::mcp_config::knowledge_provider_is_managed()?;
    let knowledge_step = if knowledge_managed {
        format!(
            "Use the Knowledge preflight artifacts in {}; stop and record a blocker unless knowledge-source-status.md confirms both source synchronization and index fingerprint validation.",
            context.unit_dir
        )
    } else {
        format!(
            "The Knowledge capability is provided by the externally configured Knowledge MCP server `{}`; do not expect a local knowledge-source-status.md, corpus sync, or local index fingerprint requirement.",
            servers.knowledge
        )
    };
    let codex = std::env::var("AUDITOR_CODEX_BIN").unwrap_or_else(|_| "codex".to_owned());
    let auditor_dir = std::env::var("AUDITOR_DIR").unwrap_or_else(|_| {
        PathBuf::from(workspace)
            .join(".auditor")
            .to_string_lossy()
            .into_owned()
    });
    let auditor_root = PathBuf::from(&auditor_dir)
        .canonicalize()
        .map_err(laravel::Error::from)?;
    let auditor_metadata = fs::symlink_metadata(&auditor_dir).map_err(laravel::Error::from)?;
    if auditor_metadata.file_type().is_symlink() || !auditor_metadata.is_dir() {
        return Err(laravel::Error::msg(format!(
            "Auditor guidance root must be a regular directory: {auditor_dir}"
        )));
    }
    let instruction_file = PathBuf::from(&auditor_dir).join("AGENTS.md");
    let instruction_metadata =
        fs::symlink_metadata(&instruction_file).map_err(laravel::Error::from)?;
    if instruction_metadata.file_type().is_symlink() || !instruction_metadata.is_file() {
        return Err(laravel::Error::msg(format!(
            "Audit instructions must be a regular file: {}",
            instruction_file.display()
        )));
    }
    let guidance_dirs = [
        PathBuf::from(&auditor_dir).join("pashov"),
        PathBuf::from(&auditor_dir).join("skills/immunefi-bugbounty-audit"),
        PathBuf::from(&auditor_dir).join("skills/bug-bounty-judgement"),
        PathBuf::from(&auditor_dir).join("templates"),
    ];
    let mut canonical_guidance_dirs = Vec::with_capacity(guidance_dirs.len());
    for directory in guidance_dirs {
        let metadata = fs::symlink_metadata(&directory).map_err(laravel::Error::from)?;
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err(laravel::Error::msg(format!(
                "Required audit guidance must be a regular directory: {}",
                directory.display()
            )));
        }
        let canonical = directory.canonicalize().map_err(laravel::Error::from)?;
        if !canonical.starts_with(&auditor_root) {
            return Err(laravel::Error::msg(format!(
                "Audit guidance resolves outside {}: {}",
                auditor_root.display(),
                directory.display()
            )));
        }
        canonical_guidance_dirs.push(canonical);
    }
    let prompt = format!(
        "# Audit one Immunefi contract unit\n\n\
         Follow {instruction_copy}, {pashov_skill}, {audit_skill}, and {judgement_skill}. These guidance files are copies stored with this isolated audit run.\n\n\
         This workflow has already selected and validated exactly one unit. Do not inspect or claim any other queue item.\n\n\
         Protocol: {protocol}\nAsset: {asset}\nUnit: {unit}\nRepository: {repository_url} ({repository_slug})\nPinned commit: {commit}\nContract: {contract_name}\nContract path: {contract_path}\n\n\
         Resolved MCP servers for this workspace: web/browser `{web}`, Immunefi `{immunefi}`, Knowledge `{knowledge}`. Use those servers for their capabilities; do not look for hardcoded server names.\n\n\
         Work only in the isolated worktree {worktree}. The production repository is read-only. {knowledge_step} Characterize this contract, query relevant Knowledge references through the resolved Knowledge MCP server `{knowledge}`, perform exactly one Pashov pass with --loop 1 for this contract and explicit in-scope source file arguments, judge candidates against the stored official scope, and make a minimal local-only PoC only for a supported candidate. Perform that pass with the Codex collaboration tools (`spawn_agent` then `wait`): the runtime limits concurrent agents, so spawn the 12 role agents in small batches (3 at a time), wait for each batch to finish, and run all 12 roles before assembling the result; if spawning is genuinely unavailable, run the 12 role prompts sequentially yourself. Never skip the pass or report it as impossible. The controller requires a completed Pashov result at .solidity-auditor/runs/<stamp>/full-report.md inside the worktree and rejects a report that lacks it or declares the pass incomplete. Do not contact projects, submit findings, interact with live contracts, or audit unrelated files.\n\n\
         Write the contract report draft to {report_draft}. Also write execution notes and Pashov/PoC artifacts under {unit_dir}. Write machine-readable findings to {findings_json} conforming to {findings_schema}, including summary, audited_at, scope_evidence, and result/coverage fields; the controller renders the final report from {report_template} in competition-report style: title, summary, root cause with code excerpt and codebase location, attack path with preconditions and steps, impact severity rationale, recommendation diff, and proof of concept where required or created. Confirmed eligible findings go in `findings`; unconfirmed candidates in `leads`; excluded, known, or out-of-scope candidates in `out_of_scope`. Use the official program rubric for severity and impact category and cite the program rule. The Rust controller will publish a validated report and update {report_index}. The report must identify blockers and uncertainty. Do not claim completion without a report.\n",
        protocol = context.protocol_id,
        asset = context.official_asset_id,
        unit = context.unit_id,
        repository_slug = context.repository_slug,
        repository_url = context.repository_url,
        commit = context.commit,
        contract_name = context.contract_name,
        contract_path = context.contract_path,
        worktree = context.worktree_dir,
        unit_dir = context.unit_dir,
        instruction_copy = PathBuf::from(&context.unit_dir)
            .join("guidance/AGENTS.md")
            .display(),
        pashov_skill = PathBuf::from(&context.unit_dir)
            .join("guidance/pashov/SKILL.md")
            .display(),
        audit_skill = PathBuf::from(&context.unit_dir)
            .join("guidance/immunefi-bugbounty-audit/SKILL.md")
            .display(),
        judgement_skill = PathBuf::from(&context.unit_dir)
            .join("guidance/bug-bounty-judgement/SKILL.md")
            .display(),
        report_draft = context.report_draft,
        findings_json = PathBuf::from(&context.unit_dir)
            .join("findings.json")
            .display(),
        findings_schema = PathBuf::from(&context.unit_dir)
            .join("guidance/templates/findings.schema.json")
            .display(),
        report_template = PathBuf::from(&context.unit_dir)
            .join("guidance/templates/report.md")
            .display(),
        report_index = PathBuf::from(&context.report_dir)
            .join("index.md")
            .display(),
        web = servers.web.as_str(),
        immunefi = servers.immunefi.as_str(),
        knowledge = servers.knowledge.as_str(),
        knowledge_step = knowledge_step,
    );
    let prompt_file = PathBuf::from(&context.unit_dir).join("unit-prompt.md");
    let unit_dir = ensure_safe_directory(
        Path::new(&context.unit_dir),
        Path::new(&context.protocol_dir),
        "audit unit run",
    )?;
    let guidance_root = ensure_safe_directory(
        &unit_dir.join("guidance"),
        &unit_dir,
        "copied audit guidance",
    )?;
    atomic_write(
        &guidance_root.join("AGENTS.md"),
        &fs::read(&instruction_file).map_err(laravel::Error::from)?,
    )?;
    for (source, destination) in canonical_guidance_dirs.iter().zip([
        "pashov",
        "immunefi-bugbounty-audit",
        "bug-bounty-judgement",
        "templates",
    ]) {
        copy_guidance_tree(source, &guidance_root.join(destination), &guidance_root)?;
    }
    atomic_write(&prompt_file, prompt.as_bytes())?;
    let final_message = unit_dir.join("codex-final.md");
    if path_entry_exists(&final_message) {
        ensure_regular_file(&unit_dir, &final_message, "Codex final message")?;
    }

    let codex_args = vec![
        codex,
        "exec".to_owned(),
        "-c".to_owned(),
        "sandbox_workspace_write.network_access=true".to_owned(),
        "--skip-git-repo-check".to_owned(),
        "--approve-for-me".to_owned(),
        "--json".to_owned(),
        "--cd".to_owned(),
        context.worktree_dir.clone(),
        "--add-dir".to_owned(),
        context.unit_dir.clone(),
        "--output-last-message".to_owned(),
        final_message.to_string_lossy().into_owned(),
        "-".to_owned(),
    ];
    let result = Process::new(codex_args)
        .input(fs::read_to_string(&prompt_file).map_err(laravel::Error::from)?)
        .timeout(std::time::Duration::from_secs(6 * 60 * 60))
        .run()
        .await?;
    let stdout = result.output().into_owned();
    let stderr = result.error_output().into_owned();
    ensure_safe_directory(
        Path::new(&context.unit_dir),
        Path::new(&context.protocol_dir),
        "audit unit run",
    )?;
    atomic_write(&unit_dir.join("codex-events.jsonl"), stdout.as_bytes())?;
    atomic_write(&unit_dir.join("codex-stderr.log"), stderr.as_bytes())?;
    crate::workflows::ensure_required_mcp_servers_available(&stderr, &servers)?;
    Ok(ProcessOutcome {
        exit_code: result.exit_code(),
    })
}

async fn block_unit(
    audit_unit_id: i64,
    context: &RunContext,
    exit_code: Option<i32>,
    blocker: &str,
) -> laravel::Result<()> {
    let failed_blocker = blocker.to_owned();
    let failed_workflow_id = context.run_id.clone();
    let failed_audit_run_id = context.audit_run_id.clone();
    laravel::db::transaction(async move |_tx| {
        let mut unit = AuditUnit::find_or_fail(audit_unit_id).await?;
        if unit.status == "done" || unit.status == "skipped" {
            return Err(laravel::Error::msg(format!(
                "Audit unit {} is already {}; the failed workflow cannot change it",
                unit.unit_id, unit.status
            )));
        }
        if unit
            .active_workflow_id
            .as_deref()
            .is_some_and(|active_id| active_id != failed_workflow_id)
        {
            return Err(laravel::Error::msg(format!(
                "Audit unit {} is owned by another workflow",
                unit.unit_id
            )));
        }
        update!(unit {
            status: "blocked".to_owned(),
            status_source: "laravel".to_owned(),
            blocker: Some(failed_blocker.clone()),
            active_workflow_id: None::<String>
        })
        .await?;
        if let Some(mut audit_run) = AuditRun::find(failed_audit_run_id.as_str()).await? {
            update!(audit_run {
                status: "blocked".to_owned(),
                phase: "failed".to_owned(),
                codex_exit_code: exit_code,
                error: Some(failed_blocker),
                finished_at: Some(laravel::now())
            })
            .await?;
        }
        Ok(())
    })
    .await
}

fn has_pashov_full_report(worktree: &Path) -> bool {
    let runs = worktree.join(".solidity-auditor").join("runs");
    let Ok(entries) = fs::read_dir(&runs) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let candidate = entry.path().join("full-report.md");
        let Ok(metadata) = fs::metadata(&candidate) else {
            return false;
        };
        if !metadata.is_file() || metadata.len() == 0 {
            return false;
        }
        let Ok(content) = fs::read_to_string(&candidate) else {
            return false;
        };
        let lower = content.to_lowercase();
        ![
            "not completed",
            "did not complete",
            "was not performed",
            "was not run",
            "thread limit",
            "pass incomplete",
        ]
        .iter()
        .any(|marker| lower.contains(marker))
    })
}

async fn finish_audit(
    audit_unit_id: i64,
    context: &RunContext,
    outcome: ProcessOutcome,
) -> laravel::Result<()> {
    ensure_audit_run_can_continue(context).await?;
    let unit_dir = ensure_safe_directory(
        Path::new(&context.unit_dir),
        Path::new(&context.protocol_dir),
        "audit unit run",
    )?;
    let exit_file = PathBuf::from(&context.unit_dir).join("exit-status.txt");
    atomic_write(
        &exit_file,
        outcome.exit_code.unwrap_or(-1).to_string().as_bytes(),
    )?;
    let report = PathBuf::from(&context.report_draft);
    if outcome.exit_code != Some(0) || !path_entry_exists(&report) {
        let blocker = format!(
            "Codex did not complete a valid report (exit code {:?}); inspect {}.",
            outcome.exit_code, context.unit_dir
        );
        block_unit(audit_unit_id, context, outcome.exit_code, &blocker).await?;
        return Err(laravel::Error::msg(blocker));
    }
    ensure_regular_file(&unit_dir, &report, "audit report draft")?;
    let draft_bytes = fs::read(&report).map_err(laravel::Error::from)?;
    if draft_bytes.is_empty() {
        return Err(laravel::Error::msg("Codex produced an empty audit report"));
    }
    if !has_pashov_full_report(Path::new(&context.worktree_dir)) {
        let blocker = format!(
            "Codex did not produce a Pashov pass result (.solidity-auditor/runs/<stamp>/full-report.md) for this unit; the report was rejected. Inspect {}.",
            context.unit_dir
        );
        block_unit(audit_unit_id, context, outcome.exit_code, &blocker).await?;
        return Err(laravel::Error::msg(blocker));
    }
    let expected = crate::workflows::findings::ExpectedFindings {
        unit_id: &context.unit_id,
        asset_id: &context.official_asset_id,
        contract_path: &context.contract_path,
    };
    let document = match crate::workflows::findings::load_and_validate(
        &unit_dir,
        Path::new(&context.worktree_dir),
        &expected,
    ) {
        Ok(document) => document,
        Err(error) => {
            let blocker = format!(
                "Codex did not produce a valid findings.json for this unit: {error}; inspect {}.",
                context.unit_dir
            );
            block_unit(audit_unit_id, context, outcome.exit_code, &blocker).await?;
            return Err(laravel::Error::msg(blocker));
        }
    };
    let report_meta = crate::workflows::findings::ReportMeta {
        asset_id: &context.official_asset_id,
        contract_name: &context.contract_name,
        contract_path: &context.contract_path,
        repository_url: &context.repository_url,
        commit: &context.commit,
    };
    let report_summary = crate::workflows::findings::summarize(&document);
    let bytes = crate::workflows::findings::render_report(&report_meta, &document).into_bytes();
    let published_report = PathBuf::from(&context.report_file);
    let report_parent = published_report
        .parent()
        .ok_or_else(|| laravel::Error::msg("Published report has no parent directory"))?;
    ensure_safe_directory(
        report_parent,
        Path::new(&context.report_dir),
        "published report directory",
    )?;
    if path_entry_exists(&published_report) {
        ensure_regular_file(
            Path::new(&context.report_dir),
            &published_report,
            "existing published report",
        )?;
        let existing = fs::read(&published_report).map_err(laravel::Error::from)?;
        if existing != bytes {
            let file_name = published_report
                .file_name()
                .and_then(|name| name.to_str())
                .ok_or_else(|| {
                    laravel::Error::msg(format!(
                        "Published report has an invalid file name: {}",
                        published_report.display()
                    ))
                })?;
            let proposed = published_report.with_file_name(format!("{file_name}.new"));
            if path_entry_exists(&proposed) {
                return Err(laravel::Error::msg(format!(
                    "Existing report differs and proposed report already exists; both files were preserved: {}",
                    published_report.display()
                )));
            }
            atomic_write(&proposed, &bytes)?;
            return Err(laravel::Error::msg(format!(
                "Existing report was preserved; proposed report is available for review at {}",
                proposed.display()
            )));
        }
    } else {
        atomic_write(&published_report, &bytes)?;
    }
    let digest = Sha256::digest(&bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let relative_report = crate::workflows::findings::relative_path(
        &published_report,
        Path::new(&context.protocol_dir),
        "Published report",
    )?;
    update_report_index(context, &report_summary)?;
    update_protocol_findings_index(context, &document, &report_summary)?;
    ensure_regular_file(
        Path::new(&context.report_dir),
        Path::new(&context.report_file),
        "published report",
    )?;
    ensure_regular_file(
        Path::new(&context.report_dir),
        &PathBuf::from(&context.report_dir).join("index.md"),
        "report index",
    )?;
    let final_workflow_id = context.run_id.clone();
    let final_audit_run_id = context.audit_run_id.clone();
    let final_report_path = relative_report.clone();
    let final_index_path = PathBuf::from(&context.report_dir)
        .join("index.md")
        .to_string_lossy()
        .into_owned();
    let findings_document = document;
    laravel::db::transaction(async move |_tx| {
        let mut unit = AuditUnit::find_or_fail(audit_unit_id).await?;
        if unit.status == "skipped" {
            return Err(laravel::Error::msg(format!(
                "Audit unit {} was skipped before its report could be finalized",
                unit.unit_id
            )));
        }
        if !matches!(unit.status.as_str(), "in_progress" | "blocked" | "done") {
            return Err(laravel::Error::msg(format!(
                "Audit unit {} changed to unexpected status {} before finalization",
                unit.unit_id, unit.status
            )));
        }
        if unit
            .active_workflow_id
            .as_deref()
            .is_some_and(|active_id| active_id != final_workflow_id)
        {
            return Err(laravel::Error::msg(format!(
                "Audit unit {} is owned by another workflow",
                unit.unit_id
            )));
        }
        let report_row = crate::models::Report::first_or_create(
            crate::models::Report::audit_unit_id.eq(audit_unit_id)
                & crate::models::Report::sha256.eq(digest.as_str()),
            laravel::model::create!(crate::models::Report {
                audit_unit_id,
                report_path: final_report_path.clone(),
                index_path: final_index_path,
                sha256: digest,
                status: "complete".to_owned(),
                result: Some(report_summary.result.clone()),
                finding_count: report_summary.finding_count,
                lead_count: report_summary.lead_count,
                max_severity: report_summary.max_severity.clone(),
                schema_version: Some(report_summary.schema_version.clone()),
                created_at: laravel::now(),
                ..
            }),
        )
        .await?;
        save_findings(
            &findings_document,
            report_row.id,
            audit_unit_id,
            unit.protocol_id,
            unit.asset_id,
        )
        .await?;
        update!(unit {
            status: "done".to_owned(),
            status_source: "laravel".to_owned(),
            report_path: Some(final_report_path),
            blocker: None::<String>,
            active_workflow_id: None::<String>
        })
        .await?;
        if let Some(mut audit_run) = AuditRun::find(final_audit_run_id.as_str()).await? {
            update!(audit_run {
                status: "done".to_owned(),
                phase: "complete".to_owned(),
                codex_exit_code: outcome.exit_code,
                finished_at: Some(laravel::now()),
                error: None::<String>
            })
            .await?;
        }
        Ok(())
    })
    .await?;
    Ok(())
}

async fn save_findings(
    document: &crate::workflows::findings::FindingsDocument,
    report_id: i64,
    audit_unit_id: i64,
    protocol_id: i64,
    asset_id: i64,
) -> laravel::Result<()> {
    let schema_version = document.schema_version.clone();
    for finding in &document.findings {
        let key = finding.id.clone();
        let attack_path_json = serialize_json("attack path", &finding.attack_path)?;
        let commands_json = serialize_json("poc commands", &finding.poc.commands)?;
        let artifacts_json = serialize_json("poc artifact paths", &finding.poc.artifact_paths)?;
        let evidence_json = serialize_json("finding evidence", &finding.evidence)?;
        Finding::first_or_create(
            Finding::report_id.eq(report_id) & Finding::finding_key.eq(key.as_str()),
            laravel::model::create!(Finding {
                report_id,
                audit_unit_id,
                protocol_id,
                asset_id,
                kind: "finding".to_owned(),
                finding_key: key,
                title: finding.title.clone(),
                severity: Some(finding.severity.clone()),
                impact_category: Some(finding.impact_category.clone()),
                eligibility: Some(finding.eligibility.clone()),
                program_rule_reference: Some(finding.program_rule_reference.clone()),
                confidence: Some(finding.confidence as i32),
                contract_path: finding.location.contract_path.clone(),
                function_name: finding.location.function.clone(),
                start_line: finding.location.start_line.map(|value| value as i32),
                end_line: finding.location.end_line.map(|value| value as i32),
                summary: finding.summary.clone(),
                root_cause: Some(finding.root_cause.clone()),
                attack_path_json: Some(attack_path_json),
                impact: Some(finding.impact.clone()),
                recommendation: Some(finding.recommendation.clone()),
                poc_status: Some(finding.poc.status.clone()),
                poc_commands_json: Some(commands_json),
                poc_result: finding.poc.result.clone(),
                poc_artifact_paths_json: Some(artifacts_json),
                evidence_json,
                pashov_ref: Some(finding.pashov_ref.clone()),
                dedup_key: finding.dedup_key.clone(),
                schema_version: schema_version.clone(),
                triage_status: "new".to_owned(),
                triage_note: None,
                triaged_at: None,
                created_at: laravel::now(),
                ..
            }),
        )
        .await?;
    }
    for lead in &document.leads {
        let key = lead.id.clone();
        let questions_json = serialize_json("lead open questions", &lead.open_questions)?;
        Finding::first_or_create(
            Finding::report_id.eq(report_id) & Finding::finding_key.eq(key.as_str()),
            laravel::model::create!(Finding {
                report_id,
                audit_unit_id,
                protocol_id,
                asset_id,
                kind: "lead".to_owned(),
                finding_key: key,
                title: lead.title.clone(),
                severity: None,
                impact_category: None,
                eligibility: Some("unconfirmed".to_owned()),
                program_rule_reference: None,
                confidence: Some(lead.confidence as i32),
                contract_path: lead.location.contract_path.clone(),
                function_name: lead.location.function.clone(),
                start_line: lead.location.start_line.map(|value| value as i32),
                end_line: lead.location.end_line.map(|value| value as i32),
                summary: lead.summary.clone(),
                root_cause: None,
                attack_path_json: None,
                impact: None,
                recommendation: None,
                poc_status: None,
                poc_commands_json: None,
                poc_result: None,
                poc_artifact_paths_json: None,
                evidence_json: questions_json,
                pashov_ref: Some(lead.pashov_ref.clone()),
                dedup_key: None,
                schema_version: schema_version.clone(),
                triage_status: "new".to_owned(),
                triage_note: None,
                triaged_at: None,
                created_at: laravel::now(),
                ..
            }),
        )
        .await?;
    }
    for item in &document.out_of_scope {
        let key = item.id.clone();
        Finding::first_or_create(
            Finding::report_id.eq(report_id) & Finding::finding_key.eq(key.as_str()),
            laravel::model::create!(Finding {
                report_id,
                audit_unit_id,
                protocol_id,
                asset_id,
                kind: "out_of_scope".to_owned(),
                finding_key: key,
                title: item.title.clone(),
                severity: None,
                impact_category: None,
                eligibility: Some("ineligible".to_owned()),
                program_rule_reference: Some(item.program_rule_reference.clone()),
                confidence: None,
                contract_path: item.location.contract_path.clone(),
                function_name: item.location.function.clone(),
                start_line: item.location.start_line.map(|value| value as i32),
                end_line: item.location.end_line.map(|value| value as i32),
                summary: item.reason.clone(),
                root_cause: None,
                attack_path_json: None,
                impact: None,
                recommendation: None,
                poc_status: None,
                poc_commands_json: None,
                poc_result: None,
                poc_artifact_paths_json: None,
                evidence_json: "[]".to_owned(),
                pashov_ref: Some(item.pashov_ref.clone()),
                dedup_key: None,
                schema_version: schema_version.clone(),
                triage_status: "new".to_owned(),
                triage_note: None,
                triaged_at: None,
                created_at: laravel::now(),
                ..
            }),
        )
        .await?;
    }
    Ok(())
}

fn serialize_json<T: serde::Serialize>(label: &str, value: &T) -> laravel::Result<String> {
    serde_json::to_string(value).map_err(|error| {
        laravel::Error::msg(format!("Unable to serialize {label} for storage: {error}"))
    })
}

fn escape_index_path(path: &str) -> String {
    path.replace('%', "%25")
        .replace(' ', "%20")
        .replace('(', "%28")
        .replace(')', "%29")
        .replace('<', "%3C")
        .replace('>', "%3E")
}

fn strip_index_block(old: &str, marker: &str) -> String {
    let mut retained = Vec::new();
    let mut skipping = false;
    for line in old.lines() {
        if line.starts_with("<!-- audit-") {
            skipping = line.trim() == marker;
            if skipping {
                continue;
            }
        }
        if skipping {
            continue;
        }
        retained.push(line);
    }
    retained.join("\n")
}

fn update_report_index(
    context: &RunContext,
    summary: &crate::workflows::findings::ReportSummary,
) -> laravel::Result<()> {
    let report_dir = PathBuf::from(&context.report_dir);
    ensure_safe_directory(
        &report_dir,
        Path::new(&context.protocol_dir),
        "report directory",
    )?;
    let index_path = report_dir.join("index.md");
    let marker = format!("<!-- audit-unit:{} -->", context.unit_id);
    let old = if path_entry_exists(&index_path) {
        ensure_regular_file(&report_dir, &index_path, "report index")?;
        fs::read_to_string(&index_path).map_err(laravel::Error::from)?
    } else {
        String::new()
    };
    let retained = strip_index_block(&old, &marker);
    let report_link = escape_index_path(&crate::workflows::findings::relative_path(
        Path::new(&context.report_file),
        &report_dir,
        "Published report",
    )?);
    let summary_suffix = if summary.finding_count > 0 {
        format!(
            "; result `{}` — {} finding(s), max severity `{}`",
            summary.result,
            summary.finding_count,
            summary.max_severity.as_deref().unwrap_or("none")
        )
    } else if summary.lead_count > 0 {
        format!(
            "; result `{}` — {} lead(s)",
            summary.result, summary.lead_count
        )
    } else {
        format!("; result `{}`", summary.result)
    };
    let new_entry = format!(
        "{marker}\n- [{}](<{report_link}>) — commit `{}`; unit `{}`{summary_suffix}",
        context.contract_path, context.commit, context.unit_id
    );
    let content = if retained.trim().is_empty() {
        format!("# Audit reports\n\n{new_entry}\n")
    } else {
        format!("{}\n\n{new_entry}\n", retained.trim_end())
    };
    atomic_write(&index_path, content.as_bytes())
}

fn update_protocol_findings_index(
    context: &RunContext,
    document: &crate::workflows::findings::FindingsDocument,
    summary: &crate::workflows::findings::ReportSummary,
) -> laravel::Result<()> {
    let protocol_dir = PathBuf::from(&context.protocol_dir);
    let reports_dir = ensure_safe_directory(
        &protocol_dir.join("reports"),
        &protocol_dir,
        "protocol reports",
    )?;
    let index_path = reports_dir.join("findings.md");
    let marker = format!("<!-- audit-findings:{} -->", context.unit_id);
    let old = if path_entry_exists(&index_path) {
        ensure_regular_file(&protocol_dir, &index_path, "protocol findings index")?;
        fs::read_to_string(&index_path).map_err(laravel::Error::from)?
    } else {
        String::new()
    };
    let retained = strip_index_block(&old, &marker);
    let has_entries = !document.findings.is_empty()
        || !document.leads.is_empty()
        || !document.out_of_scope.is_empty();
    if !has_entries {
        if !old.contains(&marker) {
            return Ok(());
        }
        let content = if retained.trim().is_empty() {
            "# Protocol findings\n".to_owned()
        } else {
            format!("{}\n", retained.trim_end())
        };
        return atomic_write(&index_path, content.as_bytes());
    }
    let report_link = escape_index_path(&crate::workflows::findings::relative_path(
        Path::new(&context.report_file),
        &protocol_dir,
        "Published report",
    )?);
    let mut block = vec![
        marker,
        format!(
            "- **{}** — unit `{}` — `{}` — [report](<{}>)",
            summary.result, context.unit_id, context.contract_path, report_link
        ),
    ];
    for finding in &document.findings {
        block.push(format!(
            "  - `[{}]` {} — {} (`{}`)",
            finding.severity.to_uppercase(),
            finding.id,
            finding.title,
            finding.location.contract_path
        ));
    }
    for lead in &document.leads {
        block.push(format!(
            "  - `[LEAD]` {} — {} (`{}`)",
            lead.id, lead.title, lead.location.contract_path
        ));
    }
    for item in &document.out_of_scope {
        block.push(format!(
            "  - `[OUT_OF_SCOPE]` {} — {} (`{}`)",
            item.id, item.title, item.location.contract_path
        ));
    }
    let mut content = if retained.trim().is_empty() {
        "# Protocol findings\n".to_owned()
    } else {
        format!("{}\n", retained.trim_end())
    };
    content.push('\n');
    content.push_str(&block.join("\n"));
    content.push('\n');
    atomic_write(&index_path, content.as_bytes())
}

fn path_entry_exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

fn copy_guidance_tree(source: &Path, destination: &Path, root: &Path) -> laravel::Result<()> {
    let metadata = fs::symlink_metadata(source).map_err(laravel::Error::from)?;
    if metadata.file_type().is_symlink() {
        return Err(laravel::Error::msg(format!(
            "Audit guidance cannot contain symbolic links: {}",
            source.display()
        )));
    }
    if metadata.is_dir() {
        ensure_safe_directory(destination, root, "copied audit guidance directory")?;
        let mut entries = fs::read_dir(source)
            .map_err(laravel::Error::from)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(laravel::Error::from)?;
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            copy_guidance_tree(&entry.path(), &destination.join(entry.file_name()), root)?;
        }
        return Ok(());
    }
    if !metadata.is_file() {
        return Err(laravel::Error::msg(format!(
            "Audit guidance must contain only regular files and directories: {}",
            source.display()
        )));
    }
    let parent = destination
        .parent()
        .ok_or_else(|| laravel::Error::msg("Copied guidance file has no parent directory"))?;
    ensure_safe_directory(parent, root, "copied audit guidance directory")?;
    if path_entry_exists(destination) {
        ensure_regular_file(root, destination, "existing copied guidance file")?;
    }
    atomic_write(
        destination,
        &fs::read(source).map_err(laravel::Error::from)?,
    )
}

fn ensure_safe_directory(path: &Path, root: &Path, label: &str) -> laravel::Result<PathBuf> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
            return Err(laravel::Error::msg(format!(
                "{} path must be a regular directory: {}",
                label,
                path.display()
            )));
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => match fs::create_dir(path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(laravel::Error::from(error)),
        },
        Err(error) => return Err(laravel::Error::from(error)),
    }
    let metadata = fs::symlink_metadata(path).map_err(laravel::Error::from)?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(laravel::Error::msg(format!(
            "{} path must be a regular directory: {}",
            label,
            path.display()
        )));
    }
    let canonical = path.canonicalize().map_err(laravel::Error::from)?;
    let canonical_root = root.canonicalize().map_err(laravel::Error::from)?;
    if !canonical.starts_with(&canonical_root) {
        return Err(laravel::Error::msg(format!(
            "{} path resolves outside {}: {}",
            label,
            canonical_root.display(),
            canonical.display()
        )));
    }
    Ok(canonical)
}

async fn verify_checkout_root(path: &Path, workspace: &Path) -> laravel::Result<()> {
    let top = Process::new([
        "git",
        "-C",
        &path.to_string_lossy(),
        "rev-parse",
        "--show-toplevel",
    ])
    .run()
    .await?
    .ensure_successful()?;
    let top = PathBuf::from(top.output().trim())
        .canonicalize()
        .map_err(laravel::Error::from)?;
    if top != path.canonicalize().map_err(laravel::Error::from)? {
        return Err(laravel::Error::msg(format!(
            "Git checkout root does not match repository path: {}",
            path.display()
        )));
    }
    let git_dir = Process::new([
        "git",
        "-C",
        &path.to_string_lossy(),
        "rev-parse",
        "--absolute-git-dir",
    ])
    .run()
    .await?
    .ensure_successful()?;
    let git_dir = PathBuf::from(git_dir.output().trim())
        .canonicalize()
        .map_err(laravel::Error::from)?;
    if !git_dir.starts_with(workspace.canonicalize().map_err(laravel::Error::from)?) {
        return Err(laravel::Error::msg(format!(
            "Git metadata resolves outside the workspace: {}",
            git_dir.display()
        )));
    }
    Ok(())
}

fn ensure_regular_file(root: &Path, path: &Path, label: &str) -> laravel::Result<()> {
    let metadata = fs::symlink_metadata(path).map_err(|error| {
        laravel::Error::msg(format!("{} is missing or unreadable: {error}", label))
    })?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(laravel::Error::msg(format!(
            "{} must be a regular file: {}",
            label,
            path.display()
        )));
    }
    let canonical = path.canonicalize().map_err(laravel::Error::from)?;
    if !canonical.starts_with(root.canonicalize().map_err(laravel::Error::from)?) {
        return Err(laravel::Error::msg(format!(
            "{} resolves outside {}: {}",
            label,
            root.display(),
            canonical.display()
        )));
    }
    Ok(())
}

fn atomic_write(path: &Path, contents: &[u8]) -> laravel::Result<()> {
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
    let mut file = fs::OpenOptions::new()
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

fn is_path_segment(value: &str) -> bool {
    !value.is_empty()
        && value != "."
        && value != ".."
        && value
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "._-".contains(character))
        && value
            .chars()
            .next()
            .is_some_and(|character| character.is_ascii_alphanumeric())
}

fn is_commit_hash(value: &str) -> bool {
    matches!(value.len(), 40 | 64) && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::{has_pashov_full_report, strip_index_block};
    use std::fs;
    use std::path::PathBuf;

    struct TempWorktree(PathBuf);

    impl TempWorktree {
        fn new(report: Option<&str>) -> Self {
            let nonce = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("system clock should be after the Unix epoch")
                .as_nanos();
            let root = std::env::temp_dir().join(format!(
                "bbworkflow-pashov-gate-{}-{nonce}",
                std::process::id()
            ));
            fs::create_dir_all(root.join(".solidity-auditor/runs/2026-12-22-0001"))
                .expect("create fake pashov run directory");
            if let Some(report) = report {
                fs::write(
                    root.join(".solidity-auditor/runs/2026-12-22-0001/full-report.md"),
                    report,
                )
                .expect("write fake full report");
            }
            Self(root)
        }
    }

    impl Drop for TempWorktree {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn accepts_a_completed_pashov_full_report() {
        let worktree = TempWorktree::new(Some("# Full report\n\n12/12 roles completed.\n"));
        assert!(has_pashov_full_report(&worktree.0));
    }

    #[test]
    fn rejects_a_missing_or_empty_full_report() {
        let missing = TempWorktree::new(None);
        assert!(!has_pashov_full_report(&missing.0));
        let empty = TempWorktree::new(Some(""));
        assert!(!has_pashov_full_report(&empty.0));
    }

    #[test]
    fn index_block_replacement_removes_old_entries_without_touching_siblings() {
        let old = "# Audit reports\n\n<!-- audit-unit:A -->\n- [a](<a.md>) — old\n\n<!-- audit-unit:B -->\n- [b](<b.md>) — keep\n";
        let retained = strip_index_block(old, "<!-- audit-unit:A -->");
        assert!(!retained.contains("audit-unit:A"));
        assert!(!retained.contains("a.md"));
        assert!(retained.contains("audit-unit:B"));
        assert!(retained.contains("b.md"));
    }

    #[test]
    fn rejects_a_report_that_declares_the_pass_incomplete() {
        for marker in [
            "Pashov pass not completed",
            "The pass did not complete.",
            "pass was not performed",
            "spawn failed: agent thread limit reached",
            "pass incomplete",
        ] {
            let worktree = TempWorktree::new(Some(marker));
            assert!(
                !has_pashov_full_report(&worktree.0),
                "marker should be rejected: {marker}"
            );
        }
    }
}
