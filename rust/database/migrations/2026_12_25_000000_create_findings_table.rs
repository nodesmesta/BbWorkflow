use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("findings", |table| {
            table.id();
            table.foreign_id("report_id").constrained();
            table.foreign_id("audit_unit_id").constrained();
            table.foreign_id("protocol_id").constrained();
            table.foreign_id("asset_id").constrained();
            table.string("kind");
            table.string("finding_key");
            table.string("title");
            table.string("severity").nullable();
            table.string("impact_category").nullable();
            table.string("eligibility").nullable();
            table.text("program_rule_reference").nullable();
            table.integer("confidence").nullable();
            table.text("contract_path");
            table.string("function_name").nullable();
            table.integer("start_line").nullable();
            table.integer("end_line").nullable();
            table.long_text("summary");
            table.long_text("root_cause").nullable();
            table.long_text("attack_path_json").nullable();
            table.long_text("impact").nullable();
            table.long_text("recommendation").nullable();
            table.string("poc_status").nullable();
            table.long_text("poc_commands_json").nullable();
            table.long_text("poc_result").nullable();
            table.long_text("poc_artifact_paths_json").nullable();
            table.long_text("evidence_json");
            table.text("pashov_ref").nullable();
            table.string("dedup_key").nullable();
            table.string("schema_version");
            table.timestamp("created_at");
            table.unique(["report_id", "finding_key"]);
            table.index(["audit_unit_id"]);
            table.index(["protocol_id", "kind"]);
            table.index(["protocol_id", "severity"]);
        })
        .await?;

    tx.schema()
        .alter("reports", |table| {
            table.string("result").nullable();
        })
        .await?;
    tx.schema()
        .alter("reports", |table| {
            table.integer("finding_count").default(0);
        })
        .await?;
    tx.schema()
        .alter("reports", |table| {
            table.integer("lead_count").default(0);
        })
        .await?;
    tx.schema()
        .alter("reports", |table| {
            table.string("max_severity").nullable();
        })
        .await?;
    tx.schema()
        .alter("reports", |table| {
            table.string("schema_version").nullable();
        })
        .await
}
