use laravel::model::model;
use laravel::time::Timestamp;

#[model]
pub struct ScopeSnapshot {
    pub id: i64,
    pub protocol_id: i64,
    pub snapshot_hash: String,
    pub status: String,
    pub official_asset_count: i32,
    pub reconciled_asset_count: i32,
    pub scope_md_path: String,
    pub manifest_path: String,
    pub manifest_json: String,
    pub evidence_json: String,
    pub checked_at: Timestamp,
    pub created_at: Timestamp,
}
