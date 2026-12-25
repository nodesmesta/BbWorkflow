use laravel::model::model;
use laravel::time::Timestamp;

#[model]
pub struct Report {
    pub id: i64,
    pub audit_unit_id: i64,
    pub report_path: String,
    pub index_path: String,
    pub sha256: String,
    pub status: String,
    pub result: Option<String>,
    pub finding_count: i32,
    pub lead_count: i32,
    pub max_severity: Option<String>,
    pub schema_version: Option<String>,
    pub created_at: Timestamp,
}
