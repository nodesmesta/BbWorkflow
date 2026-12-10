use std::collections::HashMap;

use laravel::console::{Console, command};
use laravel::model::update;
use laravel::workflow::Started;

use crate::models::{AuditUnit, Protocol};
use crate::workflows::audit_unit::AuditUnitWorkflow;

#[command("audit:list")]
pub async fn list_audit_units(
    #[arg(long)] status: Option<String>,
    #[arg(long)] protocol_id: Option<i64>,
    console: &mut Console,
) -> laravel::Result<()> {
    if let Some(status) = status.as_deref()
        && !["pending", "in_progress", "done", "blocked", "skipped"].contains(&status)
    {
        return Err(laravel::Error::msg(format!(
            "Unknown audit-unit status: {status}"
        )));
    }
    if let Some(protocol_id) = protocol_id {
        Protocol::find_or_fail(protocol_id).await?;
    }
    let mut query = AuditUnit::query();
    if let Some(status) = status {
        query = query.filter(AuditUnit::status.eq(status));
    }
    if let Some(protocol_id) = protocol_id {
        query = query.filter(AuditUnit::protocol_id.eq(protocol_id));
    }
    let units = query
        .order_by(AuditUnit::priority.desc())
        .order_by(AuditUnit::created_at.desc())
        .get()
        .await?;

    console.line("DB_ID\tUNIT_ID\tSTATUS\tCONTRACT\tCOMMIT");
    for unit in units {
        console.line(format!(
            "{}\t{}\t{}\t{}\t{}",
            unit.id, unit.unit_id, unit.status, unit.contract_path, unit.commit
        ));
        if let Some(blocker) = unit.blocker {
            console.warn(format!("  blocker: {blocker}"));
        }
    }
    Ok(())
}

#[command("audit:summary")]
pub async fn summarize_audit_units(
    #[arg(long)] protocol_id: Option<i64>,
    console: &mut Console,
) -> laravel::Result<()> {
    if let Some(protocol_id) = protocol_id {
        Protocol::find_or_fail(protocol_id).await?;
    }
    let mut query = AuditUnit::query();
    if let Some(protocol_id) = protocol_id {
        query = query.filter(AuditUnit::protocol_id.eq(protocol_id));
    }
    let units = query.get().await?;
    let statuses = ["pending", "in_progress", "done", "blocked", "skipped"];
    let mut counts = [0usize; 5];
    let mut by_asset: HashMap<(i64, i64), Vec<bool>> = HashMap::new();
    for unit in &units {
        if let Some(index) = statuses.iter().position(|status| *status == unit.status) {
            counts[index] += 1;
        }
        by_asset
            .entry((unit.protocol_id, unit.asset_id))
            .or_default()
            .push(unit.status == "done" || unit.status == "skipped");
    }
    let complete_assets = by_asset
        .values()
        .filter(|asset_units| asset_units.iter().all(|complete| *complete))
        .count();

    console.line(format!("Audit units: {}", units.len()));
    for (status, count) in statuses.iter().zip(counts) {
        console.line(format!("{status}: {count}"));
    }
    console.line(format!("Assets: {}", by_asset.len()));
    console.line(format!("Assets complete: {complete_assets}"));
    Ok(())
}

#[command("audit:skip")]
pub async fn skip_blocked_audit_unit(
    unit_id: i64,
    #[arg(long)] reason: String,
    console: &mut Console,
) -> laravel::Result<()> {
    let reason = reason.trim().to_owned();
    if reason.is_empty() {
        return Err(laravel::Error::msg("A non-empty --reason is required"));
    }
    if reason.len() > 2000 {
        return Err(laravel::Error::msg(
            "The skip reason must be 2000 bytes or fewer",
        ));
    }
    laravel::db::transaction(async move |_tx| {
        let mut unit = AuditUnit::find_or_fail(unit_id).await?;
        if unit.status != "blocked" {
            return Err(laravel::Error::msg(format!(
                "Audit unit {} must be blocked before it can be skipped (current status: {})",
                unit.unit_id, unit.status
            )));
        }
        if unit.active_workflow_id.is_some() {
            return Err(laravel::Error::msg(format!(
                "Audit unit {} still has an active workflow and cannot be skipped",
                unit.unit_id
            )));
        }
        update!(unit {
            status: "skipped".to_owned(),
            status_source: "laravel".to_owned(),
            blocker: Some(format!("Skipped by operator: {reason}")),
            active_workflow_id: None::<String>
        })
        .await?;
        Ok(())
    })
    .await?;
    console.success(format!("Marked blocked audit unit {unit_id} as skipped."));
    Ok(())
}

#[command("audit:run")]
pub async fn run_audit_unit(
    unit_id: i64,
    #[arg(long, default_value = "~/.audit")] workspace: String,
    console: &mut Console,
) -> laravel::Result<()> {
    let unit = AuditUnit::find_or_fail(unit_id).await?;
    if unit.status == "done" || unit.status == "skipped" {
        return Err(laravel::Error::msg(format!(
            "Audit unit {} has status {}; it cannot be started again.",
            unit.unit_id, unit.status
        )));
    }
    let protocol = Protocol::find_or_fail(unit.protocol_id).await?;
    if protocol.preparation_workflow_id.is_some()
        || matches!(
            protocol.status.as_str(),
            "preparing_scope" | "preparing_repositories"
        )
    {
        return Err(laravel::Error::msg(format!(
            "Protocol {} is being prepared; wait for preparation to finish before starting an audit",
            protocol.project_id
        )));
    }

    let started = AuditUnitWorkflow {
        audit_unit_id: unit.id,
        workspace: expand_workspace(workspace).to_string_lossy().into_owned(),
    }
    .start()
    .unique(format!("audit-unit:{}", unit.id))
    .await?;

    match started {
        Started::Existing(run_id) => console.info(format!(
            "Audit unit {} is already running as workflow {}.",
            unit.unit_id, run_id
        )),
        Started::New(run_id) => console.success(format!(
            "Started audit unit {} as workflow {}.",
            unit.unit_id, run_id
        )),
        Started::Pending(run_id) => console.info(format!(
            "Audit unit {} will start as workflow {} when the current database transaction commits.",
            unit.unit_id, run_id
        )),
        _ => console.info(format!("Audit unit {} was submitted.", unit.unit_id)),
    }

    Ok(())
}

fn expand_workspace(value: String) -> std::path::PathBuf {
    if value == "~" {
        return std::env::var_os("HOME")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| value.into());
    }
    if let Some(relative) = value.strip_prefix("~/") {
        if let Some(home) = std::env::var_os("HOME") {
            return std::path::PathBuf::from(home).join(relative);
        }
    }
    value.into()
}
