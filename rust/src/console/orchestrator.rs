use std::fs;
use std::path::PathBuf;

use laravel::console::{Console, command};
use laravel::model::update;
use laravel::workflow::{RunId, Started, Status};

use crate::models::{AuditUnit, Protocol, Repository};
use crate::workflows::audit_unit::AuditUnitWorkflow;
use crate::workflows::discovery::DiscoverProtocolWorkflow;
use crate::workflows::protocol_preparation::PrepareProtocolWorkflow;
use crate::workflows::repositories::PrepareRepositoriesWorkflow;

#[command("immunefy:prepare-workflow-retry")]
pub async fn prepare_workflow_retry(run_id: String, console: &mut Console) -> laravel::Result<()> {
    let run_id = run_id
        .parse::<RunId>()
        .map_err(|error| laravel::Error::msg(format!("Invalid workflow run ID: {error}")))?;
    let run = laravel::workflow::find(run_id)
        .await?
        .ok_or_else(|| laravel::Error::msg(format!("Workflow run {run_id} was not found")))?;
    if run.status() != Status::Failed {
        return Err(laravel::Error::msg(format!(
            "Workflow run {run_id} is {}, not failed",
            run.status()
        )));
    }

    let (claim_step, blocked_status, preparing_status) = match run.workflow() {
        "immunefy.prepare-protocol" => (
            "mark-preparing-scope",
            "preparation_blocked",
            "preparing_scope",
        ),
        "immunefy.prepare-repositories" => (
            "mark-preparing-repositories",
            "repository_preparation_blocked",
            "preparing_repositories",
        ),
        _ => {
            console.info(format!(
                "Workflow {run_id} has no protocol preparation lease to restore."
            ));
            return Ok(());
        }
    };
    let claim_completed = run.steps().iter().any(|step| {
        step.name() == claim_step
            && step.status() == laravel::workflow::store::EntryStatus::Completed
    });
    if !claim_completed {
        console.info(format!(
            "Workflow {run_id} has not claimed a protocol preparation lease yet."
        ));
        return Ok(());
    }

    let protocol_id = run
        .attributes()
        .get("protocol_id")
        .and_then(|id| id.parse::<i64>().ok())
        .ok_or_else(|| {
            laravel::Error::msg(format!(
                "Preparation workflow {run_id} has no valid protocol_id attribute"
            ))
        })?;
    let workflow_id = run_id.to_string();
    laravel::db::transaction(async move |_tx| {
        let mut protocol = Protocol::find_or_fail(protocol_id).await?;
        if protocol.status == preparing_status
            && protocol.preparation_workflow_id.as_deref() == Some(workflow_id.as_str())
        {
            return Ok(false);
        }
        if protocol.status != blocked_status || protocol.preparation_workflow_id.is_some() {
            return Err(laravel::Error::msg(format!(
                "Protocol {} cannot restore lease for workflow {} (status: {}, owner: {})",
                protocol.project_id,
                workflow_id,
                protocol.status,
                protocol
                    .preparation_workflow_id
                    .as_deref()
                    .unwrap_or("none")
            )));
        }
        update!(protocol {
            status: preparing_status.to_owned(),
            blocker: None::<String>,
            preparation_workflow_id: Some(workflow_id)
        })
        .await?;
        Ok(true)
    })
    .await?;
    console.info(format!(
        "Restored protocol preparation lease for workflow {run_id}."
    ));
    Ok(())
}

#[command("immunefy:run-next")]
pub async fn run_next_phase(console: &mut Console) -> laravel::Result<()> {
    let workspace = std::env::var("AUDIT_HOME").unwrap_or_else(|_| "~/.audit".to_owned());
    let workspace = expand_workspace(workspace).to_string_lossy().into_owned();
    let mut active = Protocol::query()
        .filter(Protocol::active.eq(true))
        .order_by(Protocol::id.asc())
        .limit(2)
        .get()
        .await?;

    if active.len() > 1 {
        return Err(laravel::Error::msg(
            "More than one protocol is marked active; fix the active selection before continuing",
        ));
    }
    let Some(protocol) = active.pop() else {
        let started = DiscoverProtocolWorkflow {
            workspace: workspace.clone(),
        }
        .start()
        .unique("immunefy:protocol-discovery")
        .await?;
        report_started(console, "protocol discovery", started);
        return Ok(());
    };

    if matches!(
        protocol.status.as_str(),
        "preparation_blocked" | "repository_preparation_blocked"
    ) {
        console.warn(format!(
            "Protocol {} is blocked: {}. Resolve the blocker or explicitly retry its preparation.",
            protocol.project_id,
            protocol
                .blocker
                .as_deref()
                .unwrap_or("no blocker details recorded")
        ));
        return Ok(());
    }

    if protocol.status == "preparing_repositories" {
        if let Some(workflow_id) = protocol.preparation_workflow_id.as_deref() {
            console.info(format!(
                "Protocol {} is waiting for repository preparation workflow {} to finish.",
                protocol.project_id, workflow_id
            ));
        } else {
            return Err(laravel::Error::msg(format!(
                "Protocol {} is marked as preparing repositories but has no owning workflow lease; inspect workflow history before continuing",
                protocol.project_id
            )));
        }
        return Ok(());
    }

    if needs_scope_preparation(&protocol) {
        let started = PrepareProtocolWorkflow {
            protocol_id: protocol.id,
            workspace,
        }
        .start()
        .attribute("protocol_id", protocol.id.to_string())
        .unique(format!("prepare-protocol:{}", protocol.id))
        .await?;
        report_started(
            console,
            &format!("scope preparation for {}", protocol.project_id),
            started,
        );
        return Ok(());
    }

    let all_units = AuditUnit::query()
        .filter(AuditUnit::protocol_id.eq(protocol.id))
        .get()
        .await?;
    let mut units = all_units
        .iter()
        .cloned()
        .filter(|unit| unit.status == "in_progress" || unit.status == "pending")
        .collect::<Vec<_>>();
    units.sort_by_key(|unit| {
        (
            if unit.status == "in_progress" { 0 } else { 1 },
            unit.priority,
            unit.id,
        )
    });
    let Some(unit) = units.into_iter().next() else {
        let blocked = all_units
            .iter()
            .filter(|unit| unit.status == "blocked")
            .count();
        if blocked > 0 {
            console.warn(format!(
                "Protocol {} has no pending or resumable units, but {blocked} unit(s) remain blocked. Resolve or skip them before completing the protocol.",
                protocol.project_id
            ));
            return Ok(());
        }
        if all_units.is_empty() {
            console.warn(format!(
                "Protocol {} has no imported audit units. Review its scope preparation report before considering the protocol complete.",
                protocol.project_id
            ));
            return Ok(());
        }
        complete_protocol(&protocol, &workspace).await?;
        console.success(format!(
            "Protocol {} is complete for its current queue; it has no pending or resumable unit.",
            protocol.project_id
        ));
        return Ok(());
    };

    let repository = Repository::find_or_fail(unit.repository_id).await?;
    if repository.status == "blocked"
        || (repository.status == "verified" && repository.head.as_deref() != Some(&unit.commit))
    {
        let started = PrepareRepositoriesWorkflow {
            protocol_id: protocol.id,
            workspace,
        }
        .start()
        .attribute("protocol_id", protocol.id.to_string())
        .unique(format!("prepare-repositories:{}", protocol.id))
        .await?;
        report_started(
            console,
            &format!("repository preparation for {}", protocol.project_id),
            started,
        );
        return Ok(());
    }
    if repository.status != "verified" {
        console.warn(format!(
            "Audit unit {} is waiting because repository {} is {}: {}",
            unit.unit_id,
            repository.slug,
            repository.status,
            repository
                .blocker
                .as_deref()
                .unwrap_or("no verified repository mapping is available")
        ));
        return Ok(());
    }

    let started = AuditUnitWorkflow {
        audit_unit_id: unit.id,
        workspace,
    }
    .start()
    .unique(format!("audit-unit:{}", unit.id))
    .await?;
    report_started(console, &format!("audit unit {}", unit.unit_id), started);
    Ok(())
}

fn needs_scope_preparation(protocol: &Protocol) -> bool {
    if matches!(
        protocol.status.as_str(),
        "preparation_blocked" | "complete" | "cancelled"
    ) {
        return false;
    }
    if protocol.scope_checked_at.is_none() {
        return true;
    }
    if matches!(protocol.status.as_str(), "discovered" | "preparing_scope") {
        return true;
    }
    matches!(
        (&protocol.discovered_at, &protocol.scope_checked_at),
        (Some(discovered), Some(checked)) if discovered > checked
    )
}

async fn complete_protocol(protocol: &Protocol, workspace: &str) -> laravel::Result<()> {
    let mut protocol = Protocol::find_or_fail(protocol.id).await?;
    update!(protocol {
        active: false,
        status: "complete".to_owned()
    })
    .await?;

    let state_file = PathBuf::from(workspace).join("state/active-protocol");
    if fs::read_to_string(&state_file)
        .ok()
        .is_some_and(|value| value.trim() == protocol.project_id)
    {
        fs::remove_file(state_file).map_err(laravel::Error::from)?;
    }
    Ok(())
}

fn report_started(console: &mut Console, phase: &str, started: Started) {
    match started {
        Started::Existing(run_id) => {
            console.info(format!("{phase} is already running as workflow {run_id}."))
        }
        Started::New(run_id) => console.success(format!("Started {phase} as workflow {run_id}.")),
        Started::Pending(run_id) => console.info(format!(
            "{phase} will start after the current transaction commits as workflow {run_id}."
        )),
        _ => console.info(format!("{phase} was submitted.")),
    }
}

fn expand_workspace(value: String) -> PathBuf {
    if value == "~" {
        return std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| value.into());
    }
    if let Some(relative) = value.strip_prefix("~/") {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join(relative);
        }
    }
    value.into()
}

#[cfg(test)]
mod tests {
    use super::needs_scope_preparation;
    use crate::models::Protocol;
    use laravel::time::Timestamp;

    fn protocol(
        status: &str,
        discovered_at: Option<&str>,
        scope_checked_at: Option<&str>,
    ) -> Protocol {
        Protocol {
            id: 1,
            project_id: "aave".to_owned(),
            name: "Aave".to_owned(),
            program_url: "https://immunefi.com/bug-bounty/aave/".to_owned(),
            scope_url: None,
            status: status.to_owned(),
            active: true,
            scope_checked_at: scope_checked_at.map(|value| value.parse::<Timestamp>().unwrap()),
            discovered_at: discovered_at.map(|value| value.parse::<Timestamp>().unwrap()),
            discovery_rationale: None,
            discovery_evidence_json: None,
            blocker: None,
            preparation_workflow_id: None,
            created_at: "2026-12-16T00:00:00+00:00".parse::<Timestamp>().unwrap(),
            updated_at: "2026-12-16T00:00:00+00:00".parse::<Timestamp>().unwrap(),
            __connection: Default::default(),
        }
    }

    #[test]
    fn complete_and_cancelled_protocols_never_reprepare_scope() {
        let complete = protocol(
            "complete",
            Some("2026-12-20T08:46:05+00:00"),
            Some("2026-12-16T09:14:51+00:00"),
        );
        assert!(!needs_scope_preparation(&complete));
        let cancelled = protocol("cancelled", None, None);
        assert!(!needs_scope_preparation(&cancelled));
    }

    #[test]
    fn newer_discovery_on_open_protocol_requests_scope_preparation() {
        let rediscovered = protocol(
            "scope_prepared",
            Some("2026-12-20T08:46:05+00:00"),
            Some("2026-12-16T09:14:51+00:00"),
        );
        assert!(needs_scope_preparation(&rediscovered));
        let fresh = protocol("discovered", None, None);
        assert!(needs_scope_preparation(&fresh));
    }

    #[test]
    fn preparation_blocked_protocol_is_not_restarted_automatically() {
        let blocked = protocol(
            "preparation_blocked",
            Some("2026-12-20T00:00:00+00:00"),
            Some("2026-12-16T00:00:00+00:00"),
        );
        assert!(!needs_scope_preparation(&blocked));
    }
}
