use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("findings", |table| {
            table.string("triage_status").default("new");
        })
        .await?;
    tx.schema()
        .alter("findings", |table| {
            table.long_text("triage_note").nullable();
        })
        .await?;
    tx.schema()
        .alter("findings", |table| {
            table.timestamp("triaged_at").nullable();
        })
        .await
}
