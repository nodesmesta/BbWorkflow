use laravel::inertia::{self, Page, props};
use serde::Serialize;

use crate::models::AuditUnit;

#[derive(Serialize)]
struct UnitSummary {
    id: i64,
    unit_id: String,
    status: String,
    commit: String,
    contract_path: String,
    blocker: Option<String>,
    report_path: Option<String>,
}

pub async fn show() -> laravel::Result<Page> {
    let units = AuditUnit::query()
        .order_by(AuditUnit::created_at.desc())
        .limit(50)
        .get()
        .await?
        .into_iter()
        .map(|unit| UnitSummary {
            id: unit.id,
            unit_id: unit.unit_id,
            status: unit.status,
            commit: unit.commit,
            contract_path: unit.contract_path,
            blocker: unit.blocker,
            report_path: unit.report_path,
        })
        .collect::<Vec<_>>();

    Ok(inertia::render(
        "Welcome",
        props! {
            laravelVersion => laravel::VERSION,
            units => units,
        },
    ))
}
