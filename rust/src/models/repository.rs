use laravel::model::model;
use laravel::time::Timestamp;

#[model]
pub struct Repository {
    pub id: i64,
    pub protocol_id: i64,
    pub slug: String,
    pub url: String,
    pub requested_revision: String,
    pub revision: String,
    pub sparse_paths: String,
    pub status: String,
    pub head: Option<String>,
    pub blocker: Option<String>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}
