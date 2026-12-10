use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("protocols", |table| {
            table.text("blocker").nullable();
        })
        .await?;

    tx.schema()
        .alter("audit_units", |table| {
            table.string("status_source").default("legacy");
            table.string("active_workflow_id").nullable();
        })
        .await
}
