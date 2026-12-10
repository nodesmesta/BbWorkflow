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
    pub created_at: Timestamp,
}
