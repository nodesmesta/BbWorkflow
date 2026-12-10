use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("protocols", |table| {
            table.string("preparation_workflow_id").nullable();
        })
        .await
}
