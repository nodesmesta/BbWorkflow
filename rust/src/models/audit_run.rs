use laravel::model::model;
use laravel::time::Timestamp;

#[model]
pub struct AuditRun {
    #[key]
    pub run_id: String,
    pub audit_unit_id: i64,
    pub workflow_run_id: Option<String>,
    pub attempt: i32,
    pub status: String,
    pub phase: String,
    pub run_path: String,
    pub codex_exit_code: Option<i32>,
    pub error: Option<String>,
    pub started_at: Timestamp,
    pub finished_at: Option<Timestamp>,
    pub created_at: Timestamp,
}
