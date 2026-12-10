use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("protocols", |table| {
            table.id();
            table.string("project_id").unique();
            table.string("name");
            table.text("program_url");
            table.text("scope_url").nullable();
            table.string("status");
            table.boolean("active").default(false);
            table.timestamp("scope_checked_at").nullable();
            table.timestamps();
        })
        .await?;

    tx.schema()
        .create("scope_snapshots", |table| {
            table.id();
            table.foreign_id("protocol_id").constrained();
            table.string("snapshot_hash");
            table.string("status");
            table.integer("official_asset_count");
            table.integer("reconciled_asset_count");
            table.text("scope_md_path");
            table.text("manifest_path");
            table.long_text("manifest_json");
            table.long_text("evidence_json");
            table.timestamp("checked_at");
            table.timestamp("created_at");
            table.unique(["protocol_id", "snapshot_hash"]);
        })
        .await?;

    tx.schema()
        .create("assets", |table| {
            table.id();
            table.foreign_id("protocol_id").constrained();
            table.string("official_asset_id");
            table.string("name");
            table.string("asset_type");
            table.string("network").nullable();
            table.string("address").nullable();
            table.string("address_role").nullable();
            table.string("implementation_address").nullable();
            table.string("revision").nullable();
            table.long_text("eligible_impacts_json");
            table.long_text("exclusions_json");
            table.text("repository_url").nullable();
            table.long_text("contract_paths_json");
            table.string("source_origin").nullable();
            table.string("mapping_status");
            table.long_text("evidence_json");
            table.text("blocker").nullable();
            table.timestamps();
            table.unique(["protocol_id", "official_asset_id"]);
        })
        .await?;

    tx.schema()
        .create("repositories", |table| {
            table.id();
            table.foreign_id("protocol_id").constrained();
            table.string("slug");
            table.text("url");
            table.string("requested_revision");
            table.string("revision");
            table.long_text("sparse_paths");
            table.string("status");
            table.string("head").nullable();
            table.text("blocker").nullable();
            table.timestamps();
            table.unique(["protocol_id", "slug", "revision"]);
        })
        .await?;

    tx.schema()
        .create("audit_units", |table| {
            table.id();
            table.string("unit_id").unique();
            table.string("legacy_unit_id").nullable();
            table.foreign_id("protocol_id").constrained();
            table.foreign_id("asset_id").constrained();
            table.foreign_id("repository_id").constrained();
            table.string("commit");
            table.text("contract_path");
            table.string("contract_name");
            table.integer("priority").default(0);
            table.string("status");
            table.integer("attempts").default(0);
            table.text("report_path").nullable();
            table.text("blocker").nullable();
            table.timestamps();
            table.index(["repository_id", "commit", "contract_path"]);
            table.index(["protocol_id", "status", "priority"]);
        })
        .await?;

    tx.schema()
        .create("audit_runs", |table| {
            table.string("run_id").primary();
            table.foreign_id("audit_unit_id").constrained();
            table.string("workflow_run_id").nullable();
            table.integer("attempt");
            table.string("status");
            table.string("phase");
            table.text("run_path");
            table.integer("codex_exit_code").nullable();
            table.long_text("error").nullable();
            table.timestamp("started_at");
            table.timestamp("finished_at").nullable();
            table.timestamp("created_at");
            table.index(["audit_unit_id", "attempt"]);
            table.unique(["workflow_run_id"]);
        })
        .await?;

    tx.schema()
        .create("reports", |table| {
            table.id();
            table.foreign_id("audit_unit_id").constrained();
            table.text("report_path");
            table.text("index_path");
            table.string("sha256");
            table.string("status");
            table.timestamp("created_at");
            table.unique(["audit_unit_id", "sha256"]);
        })
        .await
}
