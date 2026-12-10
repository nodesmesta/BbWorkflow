use laravel::model::model;
use laravel::time::Timestamp;

#[model]
pub struct Protocol {
    pub id: i64,
    pub project_id: String,
    pub name: String,
    pub program_url: String,
    pub scope_url: Option<String>,
    pub status: String,
    #[default]
    pub active: bool,
    pub scope_checked_at: Option<Timestamp>,
    pub discovered_at: Option<Timestamp>,
    pub discovery_rationale: Option<String>,
    pub discovery_evidence_json: Option<String>,
    pub blocker: Option<String>,
    pub preparation_workflow_id: Option<String>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}
