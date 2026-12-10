use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("protocols", |table| {
            table.timestamp("discovered_at").nullable();
            table.text("discovery_rationale").nullable();
            table.long_text("discovery_evidence_json").nullable();
        })
        .await
}
