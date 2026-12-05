use laravel::db::AnyTransaction;

/// The singleton row holding the decision-cache epoch.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query("INSERT INTO gateway_state (id, decision_epoch) VALUES (1, 0) ON CONFLICT (id) DO NOTHING")
        .statement()
        .await?;
    Ok(())
}
