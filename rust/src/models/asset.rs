use laravel::model::model;
use laravel::time::Timestamp;

#[model]
pub struct Asset {
    pub id: i64,
    pub protocol_id: i64,
    pub official_asset_id: String,
    pub name: String,
    pub asset_type: String,
    pub network: Option<String>,
    pub address: Option<String>,
    pub address_role: Option<String>,
    pub implementation_address: Option<String>,
    pub revision: Option<String>,
    pub eligible_impacts_json: String,
    pub exclusions_json: String,
    pub repository_url: Option<String>,
    pub contract_paths_json: String,
    pub source_origin: Option<String>,
    pub mapping_status: String,
    pub evidence_json: String,
    pub blocker: Option<String>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}
