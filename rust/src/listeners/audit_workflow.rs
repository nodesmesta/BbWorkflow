use laravel::event::{Event, listener};
use laravel::model::update;
use laravel::workflow::events::{RunCancelled, RunFailed};

use crate::models::{AuditRun, AuditUnit, Protocol};

#[listener]
pub async fn reconcile_failed_audit_workflow(event: Event<RunFailed>) {
    if event.workflow != "immunefy.audit-unit" {
        return;
    }

    let workflow_id = event.run_id.to_string();
    let audit_run = match AuditRun::query()
        .filter(AuditRun::workflow_run_id.eq(workflow_id.as_str()))
        .first()
        .await
    {
        Ok(audit_run) => audit_run,
        Err(error) => {
            tracing::error!(%workflow_id, %error, "Could not inspect failed audit run");
            return;
        }
    };
    let Some(audit_run) = audit_run else {
        tracing::debug!(%workflow_id, "Failed audit workflow never claimed a unit; leaving audit state unchanged");
        return;
    };
    let audit_unit_id = audit_run.audit_unit_id;

    let message = format!("Laravel workflow failed: {}", event.error);
    let run_id_for_update = workflow_id.clone();
    let result = laravel::db::transaction(async move |_tx| {
        if let Some(mut audit_run) = AuditRun::query()
            .filter(AuditRun::workflow_run_id.eq(run_id_for_update.as_str()))
            .first()
            .await?
            && audit_run.status == "in_progress"
        {
            update!(audit_run {
                status: "blocked".to_owned(),
                phase: "failed".to_owned(),
                error: Some(message.clone()),
                finished_at: Some(laravel::now())
            })
            .await?;
        }

        let mut unit = AuditUnit::find_or_fail(audit_unit_id).await?;
        if unit.status == "done"
            || unit.status == "skipped"
            || unit
                .active_workflow_id
                .as_deref()
                .is_some_and(|active_id| active_id != run_id_for_update)
        {
            return Ok(false);
        }
        if !matches!(unit.status.as_str(), "pending" | "in_progress" | "blocked") {
            return Ok(false);
        }
        update!(unit {
            status: "blocked".to_owned(),
            status_source: "laravel".to_owned(),
            blocker: Some(message),
            active_workflow_id: None::<String>
        })
        .await?;
        Ok(true)
    })
    .await;
    match result {
        Ok(true) => {}
        Ok(false) => tracing::debug!(%workflow_id, "Skipped stale failed audit workflow event"),
        Err(error) => {
            tracing::error!(%workflow_id, %error, "Could not reconcile failed audit workflow")
        }
    }
}

#[listener]
pub async fn reconcile_cancelled_audit_workflow(event: Event<RunCancelled>) {
    if event.workflow != "immunefy.audit-unit" {
        return;
    }

    let workflow_id = event.run_id.to_string();
    let Ok(Some(mut audit_run)) = AuditRun::query()
        .filter(AuditRun::workflow_run_id.eq(workflow_id.as_str()))
        .first()
        .await
    else {
        return;
    };
    let reason = event
        .reason
        .as_deref()
        .filter(|reason| !reason.trim().is_empty())
        .unwrap_or("cancelled by operator");
    let message = format!("Audit workflow cancelled: {reason}");
    if let Err(error) = update!(audit_run {
        status: "cancelled".to_owned(),
        phase: "cancelled".to_owned(),
        error: Some(message.clone()),
        finished_at: Some(laravel::now())
    })
    .await
    {
        tracing::error!(%workflow_id, %error, "Could not record cancelled audit run");
        return;
    }

    let Ok(Some(mut unit)) = AuditUnit::find(audit_run.audit_unit_id).await else {
        return;
    };
    if unit.active_workflow_id.as_deref() != Some(workflow_id.as_str())
        || unit.status != "in_progress"
    {
        return;
    }
    if let Err(error) = update!(unit {
        status: "blocked".to_owned(),
        status_source: "laravel".to_owned(),
        blocker: Some(message),
        active_workflow_id: None::<String>
    })
    .await
    {
        tracing::error!(%workflow_id, %error, "Could not release cancelled audit unit");
    }
}

#[listener]
pub async fn reconcile_cancelled_preparation_workflow(event: Event<RunCancelled>) {
    let status = match event.workflow.as_str() {
        "immunefy.prepare-protocol" => "preparing_scope",
        "immunefy.prepare-repositories" => "preparing_repositories",
        _ => return,
    };
    let blocker = event
        .reason
        .as_deref()
        .filter(|reason| !reason.trim().is_empty())
        .map(|reason| format!("Preparation workflow cancelled: {reason}"))
        .unwrap_or_else(|| "Preparation workflow cancelled by operator".to_owned());
    reconcile_preparation_workflow(event.run_id, &event.workflow, status, blocker).await;
}

#[listener]
pub async fn reconcile_failed_preparation_workflow(event: Event<RunFailed>) {
    let status = match event.workflow.as_str() {
        "immunefy.prepare-protocol" => "preparing_scope",
        "immunefy.prepare-repositories" => "preparing_repositories",
        _ => return,
    };
    reconcile_preparation_workflow(
        event.run_id,
        &event.workflow,
        status,
        format!("Preparation workflow failed: {}", event.error),
    )
    .await;
}

async fn reconcile_preparation_workflow(
    run_id: laravel::workflow::RunId,
    workflow: &str,
    expected_status: &str,
    blocker: String,
) {
    let run_id_text = run_id.to_string();
    let protocol_id = match laravel::workflow::find(run_id).await {
        Ok(Some(run)) => run
            .attributes()
            .get("protocol_id")
            .and_then(|id| id.parse::<i64>().ok()),
        Ok(None) => None,
        Err(error) => {
            tracing::error!(%run_id, %workflow, %error, "Could not inspect preparation workflow context");
            return;
        }
    };
    let Some(protocol_id) = protocol_id else {
        tracing::error!(%run_id, %workflow, "Preparation workflow has no protocol_id attribute");
        return;
    };
    let blocked_status = match workflow {
        "immunefy.prepare-protocol" => "preparation_blocked",
        "immunefy.prepare-repositories" => "repository_preparation_blocked",
        _ => return,
    };
    let result = laravel::db::transaction(async move |_tx| {
        let mut protocol = Protocol::find_or_fail(protocol_id).await?;
        if protocol.status != expected_status
            || protocol.preparation_workflow_id.as_deref() != Some(run_id_text.as_str())
        {
            return Ok(false);
        }
        update!(protocol {
            status: blocked_status.to_owned(),
            blocker: Some(blocker),
            preparation_workflow_id: None::<String>
        })
        .await?;
        Ok(true)
    })
    .await;
    match result {
        Ok(true) => {}
        Ok(false) => {
            tracing::debug!(%run_id, %workflow, "Skipped stale preparation terminal event")
        }
        Err(error) => {
            tracing::error!(%run_id, %workflow, %error, "Could not reconcile terminal preparation workflow")
        }
    }
}
