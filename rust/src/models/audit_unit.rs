use laravel::model::model;
use laravel::time::Timestamp;

#[model]
pub struct AuditUnit {
    pub id: i64,
    pub unit_id: String,
    pub legacy_unit_id: Option<String>,
    pub protocol_id: i64,
    pub asset_id: i64,
    pub repository_id: i64,
    pub commit: String,
    pub contract_path: String,
    pub contract_name: String,
    pub priority: i32,
    pub status: String,
    pub status_source: String,
    #[default]
    pub attempts: i32,
    pub active_workflow_id: Option<String>,
    pub report_path: Option<String>,
    pub blocker: Option<String>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}
